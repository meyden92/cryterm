//! Carries a Device Approval out on both devices. What the messages are for is
//! told where they are made, in `cryterm_vault`.

use std::time::Duration;

use cryterm_sync_protocol::{
    ApprovalMessage, Blob, DeviceId, DeviceState, ErrorCode, OwnDevice, VaultId,
};
use cryterm_vault::{
    ApprovalError, Approver, ComparisonNumber, JoinSync, JoinedKey, Newcomer, Protection,
    VaultError,
};
use reqwest::Method;
use serde::de::DeserializeOwned;
use tokio::{
    runtime::Handle,
    select,
    sync::oneshot,
    time::{sleep, timeout},
    try_join,
};

use crate::{Connection, SyncError, SyncedVault, synchronize::connect};

/// How long a Device Approval lasts on the Sync Server.
pub const APPROVAL_LIFETIME: Duration = Duration::from_secs(10 * 60);

/// How long to wait after a request that has brought nothing.
const PAUSE: Duration = Duration::from_secs(1);

/// Another device of the user waits for its Device Approval, or does not any more.
/// [`is_open`] tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApprovalRequest {
    pub device: DeviceId,
}

/// What the new device shows before the user confirms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JoinQuestion {
    pub number: ComparisonNumber,
    /// The Vault that the other device has.
    pub vault: VaultId,
}

/// What the existing device shows before the user confirms.
#[derive(Clone, PartialEq, Eq)]
pub struct ApprovalQuestion {
    pub number: ComparisonNumber,
    /// What the new device calls itself.
    pub device_name: String,
}

/// Why a Device Approval has brought nothing. Another one may only begin when the
/// user asks for it, or a malicious Sync Server could try as often as it wants to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndOfApproval {
    /// The user has said here that the numbers differ.
    Declined,
    /// The other device has ended it, or the user has there.
    DeclinedThere,
    Expired,
    /// Another device has answered the new one first.
    Taken,
    Tampered,
    /// The Vault that is to be passed on.
    Locked,
    Failed(SyncError),
}

/// Gets the key of the Vault for this device, which has signed in, from another one.
/// `question` comes once the user has something to compare, and `answer` tells whether
/// it is the same there. Dropping this ends the approval on both devices.
pub async fn join(
    device: JoinSync,
    question: oneshot::Sender<JoinQuestion>,
    answer: oneshot::Receiver<bool>,
) -> Result<JoinedKey, EndOfApproval> {
    let id = device.keys.id;
    let connection = Connection::new(device.server, device.token)?;
    in_time(async {
        let _: () = connection
            .send(Method::POST, "/approvals", None::<&()>)
            .await?;
        let mut exchange = Exchange::new(connection, id, id);
        let (newcomer, message) =
            Newcomer::start(id, &device.keys.private_key, &device.device_name);
        exchange.send(message).await?;
        let (newcomer, message) = newcomer.commitment(&exchange.receive().await?)?;
        exchange.send(message).await?;
        let newcomer = newcomer.reveal(&exchange.receive().await?)?;
        // Fails when nobody wants to know any more.
        let _ = question.send(JoinQuestion {
            number: newcomer.number(),
            vault: newcomer.vault_id(),
        });
        // The user may confirm on the other device first.
        let (message, ()) = try_join!(exchange.receive(), confirmation(answer))?;
        let joined = newcomer.confirm().finish(&message)?;
        exchange.wait_for_access().await?;
        exchange.is_over = true;
        Ok(joined)
    })
    .await
}

/// Whether nobody has answered the new device yet. Not if the Sync Server cannot
/// tell.
pub async fn is_open(vault: impl SyncedVault, request: ApprovalRequest) -> bool {
    let ApprovalRequest { device } = request;
    let Ok(Ok(connection)) = vault.run(connect).await else {
        return false;
    };
    let path = format!("/approvals/{device}?after=0");
    let messages = connection.send(Method::GET, &path, None::<&()>).await;
    messages.is_ok_and(|messages: Vec<ApprovalMessage>| messages.len() == 1)
}

/// Gives the new device the key of the open Vault. Everything else is as with [`join`].
pub async fn approve(
    vault: impl SyncedVault,
    request: ApprovalRequest,
    question: oneshot::Sender<ApprovalQuestion>,
    answer: oneshot::Receiver<bool>,
) -> Result<(), EndOfApproval> {
    let ApprovalRequest { device } = request;
    let connect = |vault: &mut _| Ok((connect(vault)?, own_id(vault)?));
    let (connection, own) = vault.run(connect).await?;
    let mut exchange = Exchange::new(connection?, device, own);
    in_time(async {
        let message = exchange.receive().await?;
        let start = move |vault: &mut _| Ok(Approver::start(vault, device, &message));
        let (approver, message) = vault.run(start).await??;
        exchange.send(message).await?;
        let (approver, message) = approver.nonce(&exchange.receive().await?)?;
        exchange.send(message).await?;
        // Fails when nobody wants to know any more.
        let _ = question.send(ApprovalQuestion {
            number: approver.number(),
            device_name: approver.device_name().to_owned(),
        });
        select! {
            confirmed = confirmation(answer) => confirmed?,
            // The new device has nothing more to say.
            message = exchange.receive() => {
                message?;
                return Err(EndOfApproval::Tampered);
            }
        }
        let confirm = move |vault: &mut _| Ok(approver.confirm(vault));
        exchange.send(vault.run(confirm).await??).await?;
        let path = format!("/approvals/{device}/approve");
        let _: () = exchange.request(Method::POST, &path, None).await?;
        exchange.is_over = true;
        Ok(())
    })
    .await
}

fn own_id(vault: &cryterm_vault::Vault) -> Result<DeviceId, VaultError> {
    match vault.protection() {
        Protection::SignIn { device, .. } => Ok(device),
        Protection::Password => Err(VaultError::WrongKind),
    }
}

async fn in_time<T>(
    approval: impl Future<Output = Result<T, EndOfApproval>>,
) -> Result<T, EndOfApproval> {
    let result = timeout(APPROVAL_LIFETIME, approval).await;
    result.unwrap_or(Err(EndOfApproval::Expired))
}

/// Waits until the user says that the numbers are the same.
async fn confirmation(answer: oneshot::Receiver<bool>) -> Result<(), EndOfApproval> {
    match answer.await {
        Ok(true) => Ok(()),
        _ => Err(EndOfApproval::Declined),
    }
}

/// The messages of one Device Approval. Unless it is over, dropping this ends it on
/// the other device as well.
struct Exchange {
    connection: Connection,
    /// The Sync Server names the approval after it.
    new_device: DeviceId,
    own: DeviceId,
    /// The number of the last message that this device has sent or received.
    last: u32,
    is_over: bool,
    /// It may be dropped anywhere.
    runtime: Handle,
}

impl Exchange {
    fn new(connection: Connection, new_device: DeviceId, own: DeviceId) -> Self {
        Self {
            connection,
            new_device,
            own,
            last: 0,
            is_over: false,
            runtime: Handle::current(),
        }
    }

    async fn send(&mut self, body: Blob) -> Result<(), EndOfApproval> {
        self.last += 1;
        let message = ApprovalMessage {
            sequence: self.last,
            sender: self.own,
            body,
        };
        let path = format!("/approvals/{}/messages", self.new_device);
        self.request(Method::POST, &path, Some(&message)).await
    }

    /// Waits for the next message, or for the end of the approval.
    async fn receive(&mut self) -> Result<Blob, EndOfApproval> {
        let path = format!("/approvals/{}?after={}", self.new_device, self.last);
        loop {
            let messages: Vec<ApprovalMessage> = self.request(Method::GET, &path, None).await?;
            if let Some(message) = messages.into_iter().next() {
                self.last += 1;
                return Ok(message.body);
            }
            sleep(PAUSE).await;
        }
    }

    /// The existing device approves this one only after its last message, and until then
    /// the approval can still end.
    async fn wait_for_access(&mut self) -> Result<(), EndOfApproval> {
        let path = format!("/approvals/{}?after={}", self.new_device, self.last);
        loop {
            // Comes back once the approval is finished.
            let _: Vec<ApprovalMessage> = self.request(Method::GET, &path, None).await?;
            let own: OwnDevice = self.request(Method::GET, "/device", None).await?;
            if own.state == DeviceState::Approved {
                return Ok(());
            }
            sleep(PAUSE).await;
        }
    }

    /// Tries until the Sync Server answers.
    async fn request<R: DeserializeOwned>(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&ApprovalMessage>,
    ) -> Result<R, EndOfApproval> {
        loop {
            match self.connection.send(method.clone(), path, body).await {
                Err(SyncError::Unreachable(_)) => sleep(PAUSE).await,
                Err(error) => {
                    // There may be another approval of the same device already.
                    self.is_over = true;
                    return Err(error.into());
                }
                Ok(answer) => return Ok(answer),
            }
        }
    }
}

impl Drop for Exchange {
    fn drop(&mut self) {
        if self.is_over {
            return;
        }
        let connection = self.connection.clone();
        let path = format!("/approvals/{}", self.new_device);
        self.runtime.spawn(async move {
            // Not for longer, because it would end the next approval of the device too.
            for _ in 0..3 {
                match connection.send(Method::DELETE, &path, None::<&()>).await {
                    Err(SyncError::Unreachable(_)) => sleep(PAUSE).await,
                    Err(error) => {
                        return tracing::info!("the device approval had ended already: {error}");
                    }
                    Ok(()) => return,
                }
            }
            tracing::info!("the other device waits until the device approval expires");
        });
    }
}

impl From<SyncError> for EndOfApproval {
    fn from(error: SyncError) -> Self {
        match error {
            // The new device may also have begun another one, or have been removed.
            SyncError::Refused(ErrorCode::NotFound | ErrorCode::Stale) => Self::DeclinedThere,
            SyncError::Refused(ErrorCode::Expired) => Self::Expired,
            SyncError::Refused(ErrorCode::Taken) => Self::Taken,
            error => Self::Failed(error),
        }
    }
}

impl From<ApprovalError> for EndOfApproval {
    fn from(error: ApprovalError) -> Self {
        match error {
            ApprovalError::OutOfOrder | ApprovalError::Tampered => Self::Tampered,
            ApprovalError::Locked => Self::Locked,
        }
    }
}

impl From<VaultError> for EndOfApproval {
    fn from(_: VaultError) -> Self {
        Self::Locked
    }
}
