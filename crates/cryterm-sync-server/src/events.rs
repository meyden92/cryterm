use axum::{
    extract::{FromRequestParts, State},
    http::{HeaderName, request::Parts},
    response::{
        IntoResponse, Sse,
        sse::{self, KeepAlive},
    },
};
use cryterm_sync_protocol::{DeviceId, Event, KEEP_ALIVE};
use futures_util::stream::{self, Stream, StreamExt};
use tokio::{
    sync::{broadcast, watch},
    time::timeout,
};

use crate::{
    SyncServer,
    access::{Approved, UserId},
    approvals,
    refusal::{Refusal, in_time},
};

/// How many messages may wait for a slow connection before it is closed.
const BACKLOG: usize = 256;

/// Passes events on to the open connections of this process. Nothing is kept
/// for a device that is not connected: it fetches everything after connecting, and
/// [`events`] begins with the open Device Approvals.
pub struct Events {
    messages: broadcast::Sender<Message>,
    closed: watch::Sender<bool>,
}

#[derive(Clone)]
enum Message {
    Event {
        to: UserId,
        /// The device that caused it and needs no report.
        except: Option<DeviceId>,
        event: Event,
    },
    DisconnectUser(UserId),
    DisconnectDevice(DeviceId),
}

impl Events {
    pub(crate) fn new() -> Self {
        Self {
            messages: broadcast::Sender::new(BACKLOG),
            closed: watch::Sender::new(false),
        }
    }

    /// Reports an event to all connected devices of the user. Call it after the
    /// change is committed, because the devices fetch it at once.
    pub fn publish(&self, user: UserId, event: Event) {
        self.send(Message::Event {
            to: user,
            except: None,
            event,
        });
    }

    /// Like [`publish`](Self::publish), but not to the device that made the
    /// change.
    pub fn publish_to_others(&self, user: UserId, device: DeviceId, event: Event) {
        self.send(Message::Event {
            to: user,
            except: Some(device),
            event,
        });
    }

    /// Ends the connections of a user who was blocked or has no approved devices
    /// any more. Call it after the change is committed, or the devices can connect again.
    pub fn disconnect_user(&self, user: UserId) {
        self.send(Message::DisconnectUser(user));
    }

    /// Ends the connection of a device that is no longer approved. Call it after
    /// the change is committed, or the device can connect again.
    pub fn disconnect_device(&self, device: DeviceId) {
        self.send(Message::DisconnectDevice(device));
    }

    /// Ends all connections, also those that are only being opened.
    pub(crate) fn close(&self) {
        self.closed.send_replace(true);
    }

    pub(crate) fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    /// Waits for [`close`](Self::close).
    pub(crate) async fn closed(&self) {
        // Cannot fail, because `self` holds the sender.
        let _ = self.closed.subscribe().wait_for(|closed| *closed).await;
    }

    fn send(&self, message: Message) {
        // Fails when nobody is connected.
        let _ = self.messages.send(message);
    }

    /// What the device is to hear of from now on. Ends when it loses its access.
    pub(crate) fn subscribe(
        &self,
        user: UserId,
        device: DeviceId,
    ) -> impl Stream<Item = Event> + use<> {
        let receivers = (self.messages.subscribe(), self.closed.subscribe());
        stream::unfold(receivers, move |(mut messages, mut closed)| async move {
            loop {
                let message = tokio::select! {
                    biased;
                    () = async { drop(closed.wait_for(|closed| *closed).await) } => return None,
                    message = messages.recv() => message,
                };
                match message {
                    Ok(Message::Event { to, except, event })
                        if to == user && except != Some(device) =>
                    {
                        return Some((event, (messages, closed)));
                    }
                    Ok(Message::DisconnectUser(blocked)) if blocked == user => return None,
                    Ok(Message::DisconnectDevice(removed)) if removed == device => return None,
                    Ok(_) => {}
                    // The connection was too slow and has missed messages. The
                    // device connects again and fetches everything.
                    Err(_) => return None,
                }
            }
        })
    }
}

/// `GET /events`
pub async fn events(
    State(server): State<SyncServer>,
    Approved { user, device }: Approved,
    mut parts: Parts,
) -> Result<impl IntoResponse, Refusal> {
    let events = server.events().subscribe(user, device);
    // Once more, because the device can have been removed just before it was
    // subscribed, and would then never be disconnected.
    Approved::from_request_parts(&mut parts, &server).await?;
    let waiting = in_time(approvals::open(&server, user, device)).await?;
    let waiting = waiting.into_iter().map(|device| Event::Approval { device });

    let events = stream::iter(waiting).chain(events);
    let events = stream::unfold((server, Box::pin(events)), move |(server, mut events)| {
        async move {
            loop {
                if let Ok(event) = timeout(KEEP_ALIVE, events.next()).await {
                    return Some((event?, (server, events)));
                }
                // The reason of a failure is logged.
                let _ = note_seen(&server, device).await;
            }
        }
    });
    let events = events.map(|event| sse::Event::default().json_data(event));
    // Keeps nginx from holding events back.
    let unbuffered = [(HeaderName::from_static("x-accel-buffering"), "no")];
    Ok((
        unbuffered,
        Sse::new(events).keep_alive(KeepAlive::new().interval(KEEP_ALIVE)),
    ))
}

/// A connected device sends no other requests as long as nothing changes.
async fn note_seen(server: &SyncServer, device: DeviceId) -> Result<(), Refusal> {
    in_time(async {
        sqlx::query(
            "UPDATE devices SET last_seen = now()
             WHERE id = $1 AND last_seen < now() - interval '1 minute'",
        )
        .bind(device.0)
        .execute(server.pool())
        .await?;
        Ok(())
    })
    .await
}
