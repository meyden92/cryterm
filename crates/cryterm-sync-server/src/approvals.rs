//! Device Approvals: passes the messages between a new device and the approved
//! one that answers it, without understanding them.

use std::time::Duration;

use axum::{
    Json,
    extract::{FromRequestParts, Query, State, rejection::QueryRejection},
    http::{StatusCode, request::Parts},
};
use cryterm_sync_protocol::{
    ApprovalId, ApprovalMessage, ApprovalMessages, Blob, DeviceId, DeviceState, ErrorCode, Event,
    VaultId,
};
use futures_util::StreamExt;
use serde::Deserialize;
use sqlx::PgConnection;
use tokio::{pin, time::Instant, time::timeout_at};

use crate::{
    SyncServer,
    access::{Approved, NotRemoved, PathDevice, UserId},
    body::Body,
    devices, random,
    refusal::{Refusal, in_time},
};

const MAX_MESSAGES: i32 = 8;

/// How long a request waits for the next message.
const POLL_TIMEOUT: Duration = Duration::from_secs(25);

/// A Device Approval as one of the devices of its user may see it.
struct Approval {
    id: ApprovalId,
    /// Nobody has answered the new device yet.
    is_open: bool,
    /// The approver has approved the device.
    is_finished: bool,
}

/// The approval that the query names. The new device may have begun another one
/// meanwhile, which has to be left alone.
#[derive(Deserialize)]
pub struct Named {
    approval: ApprovalId,
}

impl<S: Send + Sync> FromRequestParts<S> for Named {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Refusal> {
        match Query::from_request_parts(parts, state).await {
            Ok(Query(named)) => Ok(named),
            Err(_) => Err(Refusal(ErrorCode::InvalidRequest)),
        }
    }
}

/// Like [`find`], but only if it is the approval that the request names.
async fn find_named(
    database: &mut PgConnection,
    sender: &NotRemoved,
    device: DeviceId,
    named: Named,
) -> Result<Approval, Refusal> {
    let approval = find(database, sender, device).await?;
    if approval.id != named.approval {
        return Err(Refusal(ErrorCode::NotFound));
    }
    Ok(approval)
}

/// Finds the approval of a device and makes sure that `sender` takes part in it
/// or still can. Locks it, so that the new device does not replace it meanwhile.
async fn find(
    database: &mut PgConnection,
    sender: &NotRemoved,
    device: DeviceId,
) -> Result<Approval, Refusal> {
    type Row = ([u8; 16], Option<[u8; 16]>, bool, bool);
    let row: Option<Row> = sqlx::query_as(
        "SELECT id, approver, finished, started_at < now() - interval '10 minutes' FROM approvals
         WHERE device_id = $1 AND user_id = $2 FOR UPDATE",
    )
    .bind(device.0)
    .bind(sender.user.0)
    .fetch_optional(database)
    .await?;
    let is_new_device = sender.device == device;
    let Some((id, approver, is_finished, is_expired)) =
        row.filter(|_| is_new_device || sender.state == DeviceState::Approved)
    else {
        return Err(Refusal(ErrorCode::NotFound));
    };
    if is_expired {
        return Err(Refusal(ErrorCode::Expired));
    }
    if !is_new_device && approver.is_some_and(|approver| approver != sender.device.0) {
        return Err(Refusal(ErrorCode::Taken));
    }
    Ok(Approval {
        id: ApprovalId(id),
        is_open: approver.is_none(),
        is_finished,
    })
}

/// `POST /approvals`
pub async fn begin(
    State(server): State<SyncServer>,
    sender: NotRemoved,
) -> Result<Json<ApprovalId>, Refusal> {
    let NotRemoved { user, device, .. } = sender;
    let id = ApprovalId(random());
    in_time(async {
        let (mut transaction, _) = sender.begin(&server).await?;
        // Together with its messages.
        sqlx::query("DELETE FROM approvals WHERE device_id = $1")
            .bind(device.0)
            .execute(&mut *transaction)
            .await?;
        sqlx::query("INSERT INTO approvals (device_id, user_id, id) VALUES ($1, $2, $3)")
            .bind(device.0)
            .bind(user.0)
            .bind(id.0)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    })
    .await?;
    let event = Event::Approval { device };
    server.events().publish_to_others(user, device, event);
    Ok(Json(id))
}

/// `POST /approvals/{device}/messages`
pub async fn send(
    State(server): State<SyncServer>,
    sender: NotRemoved,
    PathDevice(device): PathDevice,
    named: Named,
    Body(message): Body<ApprovalMessage>,
) -> Result<StatusCode, Refusal> {
    let sequence = i32::try_from(message.sequence)
        .ok()
        .filter(|sequence| (1..=MAX_MESSAGES).contains(sequence))
        .filter(|_| message.sender == sender.device)
        .ok_or(Refusal(ErrorCode::InvalidRequest))?;
    in_time(async {
        let (mut transaction, sender) = sender.begin(&server).await?;
        let approval = find_named(&mut transaction, &sender, device, named).await?;
        // The answer to the first try can have been lost, and the other device can
        // have replied already.
        let is_repeated: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM approval_messages
             WHERE device_id = $1 AND sequence = $2 AND sender = $3 AND body = $4)",
        )
        .bind(device.0)
        .bind(sequence)
        .bind(sender.device.0)
        .bind(&message.body.0)
        .fetch_one(&mut *transaction)
        .await?;
        if is_repeated {
            return Ok(());
        }
        let next: i32 = sqlx::query_scalar(
            "SELECT coalesce(max(sequence), 0) + 1 FROM approval_messages WHERE device_id = $1",
        )
        .bind(device.0)
        .fetch_one(&mut *transaction)
        .await?;
        if approval.is_finished {
            return Err(Refusal(ErrorCode::NotFound));
        }
        if sequence != next {
            return Err(Refusal(ErrorCode::Stale));
        }
        if approval.is_open && sender.device != device {
            sqlx::query("UPDATE approvals SET approver = $1 WHERE device_id = $2")
                .bind(sender.device.0)
                .bind(device.0)
                .execute(&mut *transaction)
                .await?;
        }
        sqlx::query(
            "INSERT INTO approval_messages (device_id, sequence, user_id, sender, body)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(device.0)
        .bind(sequence)
        .bind(sender.user.0)
        .bind(sender.device.0)
        .bind(message.body.0)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    })
    .await?;
    // Also to those that do not take part, because the first answer ends it for
    // them.
    let event = Event::Approval { device };
    server
        .events()
        .publish_to_others(sender.user, sender.device, event);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct After {
    /// The number of the last message the device has.
    after: u32,
}

/// `GET /approvals/{device}`: the messages after a certain one. Waits for the
/// next if there is none, and answers with an empty list if none comes in time or
/// ever, because the device is approved.
pub async fn receive(
    State(server): State<SyncServer>,
    sender: NotRemoved,
    PathDevice(device): PathDevice,
    after: Result<Query<After>, QueryRejection>,
) -> Result<Json<ApprovalMessages>, Refusal> {
    let Query(After { after }) = after.map_err(|_| Refusal(ErrorCode::InvalidRequest))?;
    let after = i32::try_from(after).map_err(|_| Refusal(ErrorCode::InvalidRequest))?;
    // Before the first look, so that no message slips through.
    let events = server.events().subscribe(sender.user, sender.device);
    pin!(events);
    let deadline = Instant::now() + POLL_TIMEOUT;
    loop {
        let (answer, is_finished) = in_time(messages_after(&server, sender, device, after)).await?;
        if !answer.messages.is_empty() || is_finished {
            return Ok(Json(answer));
        }
        // Ends when the device loses its access or the Sync Server stops. If it
        // asks again, it learns the reason.
        let news = async {
            while let Some(event) = events.next().await {
                if event == (Event::Approval { device }) {
                    return true;
                }
            }
            false
        };
        if !timeout_at(deadline, news).await.unwrap_or(false) {
            return Ok(Json(answer));
        }
    }
}

/// Also tells whether there can be no more messages.
async fn messages_after(
    server: &SyncServer,
    sender: NotRemoved,
    device: DeviceId,
    after: i32,
) -> Result<(ApprovalMessages, bool), Refusal> {
    let mut transaction = server.pool().begin().await?;
    let sender = sender.check_again(&mut transaction).await?;
    let approval = find(&mut transaction, &sender, device).await?;
    // It has messages of an approval that the new device has replaced.
    if approval.is_open && sender.device != device && after > 0 {
        return Err(Refusal(ErrorCode::NotFound));
    }
    let messages: Vec<(i32, [u8; 16], Vec<u8>)> = sqlx::query_as(
        "SELECT sequence, sender, body FROM approval_messages
         WHERE device_id = $1 AND sequence > $2 ORDER BY sequence",
    )
    .bind(device.0)
    .bind(after)
    .fetch_all(&mut *transaction)
    .await?;
    transaction.commit().await?;
    let messages = messages
        .into_iter()
        .map(|(sequence, sender, body)| ApprovalMessage {
            sequence: sequence.unsigned_abs(),
            sender: DeviceId(sender),
            body: Blob(body),
        });
    let answer = ApprovalMessages {
        approval: approval.id,
        messages: messages.collect(),
    };
    Ok((answer, approval.is_finished))
}

/// `POST /approvals/{device}/approve`
pub async fn approve(
    State(server): State<SyncServer>,
    sender: Approved,
    PathDevice(device): PathDevice,
    named: Named,
) -> Result<StatusCode, Refusal> {
    let Approved {
        user,
        device: approver,
    } = sender;
    in_time(async {
        let mut transaction = sender.begin(&server).await?;
        let vault = sqlx::query_scalar("SELECT vault_id FROM vaults WHERE user_id = $1")
            .bind(user.0)
            .fetch_optional(&mut *transaction)
            .await?;
        let vault = VaultId(vault.ok_or(Refusal(ErrorCode::NoVault))?);
        let approval = find_named(&mut transaction, &sender.into(), device, named).await?;
        // Without an answer the two have not compared anything, and a device
        // cannot answer itself.
        if approval.is_open || approver == device {
            return Err(Refusal(ErrorCode::NotFound));
        }
        devices::approve(&mut transaction, device, vault).await?;
        sqlx::query("UPDATE approvals SET finished = true WHERE device_id = $1")
            .bind(device.0)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    })
    .await?;
    let events = server.events();
    events.publish_to_others(user, approver, Event::Approval { device });
    events.publish_to_others(user, approver, Event::Devices);
    Ok(StatusCode::NO_CONTENT)
}

/// The new devices of a user that nobody has answered yet, apart from `except`.
pub async fn open(
    server: &SyncServer,
    user: UserId,
    except: DeviceId,
) -> Result<Vec<DeviceId>, Refusal> {
    let devices: Vec<[u8; 16]> = sqlx::query_scalar(
        "SELECT device_id FROM approvals
         WHERE user_id = $1 AND device_id <> $2 AND approver IS NULL
             AND started_at >= now() - interval '10 minutes'",
    )
    .bind(user.0)
    .bind(except.0)
    .fetch_all(server.pool())
    .await?;
    Ok(devices.into_iter().map(DeviceId).collect())
}

/// `DELETE /approvals/{device}`: the new device gives up, or an approved one
/// declines. A new device that gives up after it has been approved loses the access
/// again.
pub async fn end(
    State(server): State<SyncServer>,
    sender: NotRemoved,
    PathDevice(device): PathDevice,
    named: Named,
) -> Result<StatusCode, Refusal> {
    let had_access = in_time(async {
        let (mut transaction, sender) = sender.begin(&server).await?;
        let approval = find_named(&mut transaction, &sender, device, named).await?;
        // The new device may not have fetched the last message yet.
        if approval.is_finished && sender.device != device {
            return Err(Refusal(ErrorCode::NotFound));
        }
        if approval.is_finished {
            sqlx::query("UPDATE devices SET state = 'waiting' WHERE id = $1")
                .bind(device.0)
                .execute(&mut *transaction)
                .await?;
        }
        sqlx::query("DELETE FROM approvals WHERE device_id = $1")
            .bind(device.0)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(approval.is_finished)
    })
    .await?;
    let events = server.events();
    events.publish_to_others(sender.user, sender.device, Event::Approval { device });
    if had_access {
        events.disconnect_device(device);
        events.publish_to_others(sender.user, sender.device, Event::Devices);
    }
    Ok(StatusCode::NO_CONTENT)
}
