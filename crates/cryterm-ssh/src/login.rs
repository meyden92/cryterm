use std::{fmt, sync::Arc};

use russh::{
    MethodKind, MethodSet,
    client::{AuthResult, Handle, KeyboardInteractiveAuthResponse, Prompt},
    keys::{Algorithm, HashAlg, PrivateKeyWithHashAlg},
};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use crate::{
    EndReason, PrivateKey, SessionEvent,
    client::{Client, ClientError},
    host_text::plain,
    owner::Owner,
    transport::SharedConnection,
};

/// How many passwords the Host may reject, the saved one included.
const MAX_REJECTED_PASSWORDS: usize = 3;

/// How often to answer questions of the Host that are not about the password,
/// when it rejects the answers.
const MAX_CONVERSATIONS: usize = 3;

/// How many questions the Host may ask at once.
const MAX_PROMPTS: usize = 10;

/// What to log in with. A Host may ask for one or for both of key and password.
pub struct Login {
    pub user: String,
    /// Behind a pointer, because moving a key would leave copies in memory that
    /// nothing overwrites.
    pub key: Option<Arc<PrivateKey>>,
    /// Sent once at most. After that, or without one, the session asks.
    pub password: Option<Zeroizing<String>>,
}

/// Without the contents, so that no log can show them.
impl fmt::Debug for Login {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Login").finish_non_exhaustive()
    }
}

/// What the login needs to know.
#[derive(Clone, PartialEq, Eq)]
pub enum LoginQuestion {
    /// The password of the user.
    Password(PasswordReason),
    /// Whatever else the Host wants to know, such as a one-time code, in its own
    /// words. They are freed of everything that could make them look like more
    /// than text, but nothing in them has to be true.
    FromHost {
        name: String,
        instructions: String,
        prompts: Vec<HostPrompt>,
    },
}

/// Why the password is needed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordReason {
    NoneSaved,
    /// The Host does not take the key, and there is no saved password.
    KeyRejected,
    /// The Host has rejected the password it got last.
    Rejected,
}

#[derive(Clone, PartialEq, Eq)]
pub struct HostPrompt {
    pub text: String,
    /// Whether the answer may be seen while it is typed.
    pub echo: bool,
}

enum LoginAnswer {
    Answers(Vec<Zeroizing<String>>),
    Cancel,
}

/// Asks for what the login needs. Dropping it means that there is no answer, and
/// the login fails.
pub struct LoginPrompt {
    question: LoginQuestion,
    answer: oneshot::Sender<LoginAnswer>,
}

impl LoginPrompt {
    /// The prompt, and the place where its answer arrives.
    fn new(question: LoginQuestion) -> (Self, oneshot::Receiver<LoginAnswer>) {
        let (answer, receiver) = oneshot::channel();
        (Self { question, answer }, receiver)
    }

    pub fn question(&self) -> &LoginQuestion {
        &self.question
    }

    /// Takes the password, or one answer for each prompt of the Host. They reach
    /// the Host as they are.
    pub fn answer(self, answers: Vec<Zeroizing<String>>) {
        // Fails when the session is over by now.
        let _ = self.answer.send(LoginAnswer::Answers(answers));
    }

    /// Closes the session.
    pub fn cancel(self) {
        let _ = self.answer.send(LoginAnswer::Cancel);
    }
}

/// Without the question, so that no log can show it.
impl fmt::Debug for LoginPrompt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LoginPrompt")
            .finish_non_exhaustive()
    }
}

/// Logs in to a Host whose key is confirmed. Tries the key, then the questions of
/// the Host, then the password, as far as the Host offers them, and goes on with
/// what it still asks for after accepting one of them.
pub(crate) async fn log_in(
    connection: Handle<Client>,
    login: Login,
    owner: &Owner,
    transport: SharedConnection,
) -> Result<Handle<Client>, EndReason> {
    let Login {
        user,
        key,
        password,
    } = login;
    let mut attempt = Attempt {
        connection,
        owner,
        transport,
        user,
        key,
        key_rejected: false,
        saved_password: password,
        password_reason: PasswordReason::NoneSaved,
        rejected_passwords: 0,
        conversations_left: MAX_CONVERSATIONS,
    };
    let mut result = match attempt.key {
        // Asking first what the Host offers would only take longer.
        Some(_) => attempt.try_key().await,
        None => attempt.ask_for_methods().await,
    };
    while let AuthResult::Failure {
        remaining_methods,
        partial_success,
    } = result
    {
        if partial_success {
            // From here on the Host may take what it did not take before.
            attempt.key_rejected = false;
            attempt.password_reason = PasswordReason::NoneSaved;
            attempt.conversations_left = MAX_CONVERSATIONS;
        }
        let offers = |method| remaining_methods.contains(&method);
        result = if offers(MethodKind::PublicKey) && attempt.key.is_some() && !attempt.key_rejected
        {
            attempt.try_key().await
        } else if offers(MethodKind::KeyboardInteractive) && attempt.conversations_left > 0 {
            attempt.converse().await?
        } else if offers(MethodKind::Password) {
            attempt.try_password().await?
        } else {
            return Err(refusal(attempt.connection).await);
        };
    }
    Ok(attempt.connection)
}

struct Attempt<'a> {
    connection: Handle<Client>,
    owner: &'a Owner,
    transport: SharedConnection,
    user: String,
    /// Gone once the Host has accepted it.
    key: Option<Arc<PrivateKey>>,
    key_rejected: bool,
    /// Gone once the Host has got it.
    saved_password: Option<Zeroizing<String>>,
    /// Why to ask for a password next.
    password_reason: PasswordReason,
    rejected_passwords: usize,
    conversations_left: usize,
}

impl Attempt<'_> {
    async fn ask_for_methods(&mut self) -> AuthResult {
        let result = self.connection.authenticate_none(&self.user).await;
        result.unwrap_or_else(|_| nothing_left())
    }

    async fn try_key(&mut self) -> AuthResult {
        let key = self.key.clone().expect("only called with a key");
        let result = self.send_key(key).await.unwrap_or_else(|_| nothing_left());
        match result {
            AuthResult::Failure {
                partial_success: false,
                ..
            } => {
                self.key_rejected = true;
                if self.rejected_passwords == 0 {
                    self.password_reason = PasswordReason::KeyRejected;
                }
            }
            _ => self.key = None,
        }
        result
    }

    async fn send_key(&mut self, key: Arc<PrivateKey>) -> Result<AuthResult, russh::Error> {
        // Only used for RSA. SHA-1, which an old Host may ask for, is left out.
        let mut hash = HashAlg::Sha512;
        if matches!(key.algorithm(), Algorithm::Rsa { .. })
            && let Some(Some(supported)) = self.connection.best_supported_rsa_hash().await?
        {
            hash = supported;
        }
        let key = PrivateKeyWithHashAlg::new(key, Some(hash));
        self.connection
            .authenticate_publickey(&self.user, key)
            .await
    }

    async fn try_password(&mut self) -> Result<AuthResult, EndReason> {
        let result = match self.saved_password.take() {
            Some(password) => self.send_password(password).await,
            None => {
                let (prompt, answer) =
                    LoginPrompt::new(LoginQuestion::Password(self.password_reason));
                // russh goes on reading, so the end shows in its handle.
                let ended = async { reason_of((&mut self.connection).await) };
                let stop = self.owner.stop;
                let event = SessionEvent::LoginQuestion { stop, prompt };
                let password = the_password(answers(self.owner.ask(event, answer, ended).await?)?);
                let owner = self.owner;
                let checked = owner.check(self.send_password(password)).await;
                checked.map_err(|_| EndReason::TimedOut)?
            }
        };
        // Nothing left may also mean that the connection is gone.
        if let AuthResult::Failure {
            partial_success: false,
            remaining_methods,
        } = &result
            && !remaining_methods.is_empty()
        {
            self.count_rejected_password()?;
        }
        Ok(result)
    }

    async fn send_password(&mut self, password: Zeroizing<String>) -> AuthResult {
        let result = self
            .connection
            .authenticate_password(&self.user, password.as_str())
            .await;
        result.unwrap_or_else(|_| nothing_left())
    }

    /// Lets the Host ask its questions, of which one may be for the password.
    async fn converse(&mut self) -> Result<AuthResult, EndReason> {
        let mut password_sent = false;
        let mut owner_asked = false;
        let mut response = self
            .connection
            .authenticate_keyboard_interactive_start(&self.user, None)
            .await;
        loop {
            let (name, instructions, prompts) = match response {
                Ok(KeyboardInteractiveAuthResponse::InfoRequest {
                    name,
                    instructions,
                    prompts,
                }) => (name, instructions, prompts),
                Ok(KeyboardInteractiveAuthResponse::Success) => return Ok(AuthResult::Success),
                Ok(KeyboardInteractiveAuthResponse::Failure {
                    remaining_methods,
                    partial_success,
                }) => {
                    if !partial_success {
                        if password_sent {
                            self.count_rejected_password()?;
                        } else if owner_asked {
                            self.conversations_left -= 1;
                        } else {
                            // The next one would be no different.
                            self.conversations_left = 0;
                        }
                    }
                    return Ok(AuthResult::Failure {
                        remaining_methods,
                        partial_success,
                    });
                }
                Err(_) => return Ok(nothing_left()),
            };
            if prompts.len() > MAX_PROMPTS {
                tracing::warn!("the host asks too many questions at once");
                return Err(EndReason::AuthenticationRejected);
            }
            let prompts: Vec<_> = prompts.into_iter().map(HostPrompt::from).collect();
            let mut is_from_owner = false;
            let answers = if prompts.is_empty() {
                Vec::new()
            } else if asks_for_password(&prompts) {
                if password_sent {
                    // It asks again in the same conversation.
                    self.count_rejected_password()?;
                }
                password_sent = true;
                let password = match self.saved_password.take() {
                    Some(password) => password,
                    None => {
                        is_from_owner = true;
                        let question = LoginQuestion::Password(self.password_reason);
                        the_password(self.ask_in_conversation(question).await?)
                    }
                };
                vec![password]
            } else {
                owner_asked = true;
                is_from_owner = true;
                let question = LoginQuestion::FromHost {
                    name: plain(&name),
                    instructions: plain(&instructions),
                    prompts,
                };
                self.ask_in_conversation(question).await?
            };
            let answers = answers.iter().map(|answer| answer.to_string()).collect();
            let checking = self
                .connection
                .authenticate_keyboard_interactive_respond(answers);
            response = if is_from_owner {
                let checked = self.owner.check(checking).await;
                checked.map_err(|_| EndReason::TimedOut)?
            } else {
                checking.await
            };
        }
    }

    async fn ask_in_conversation(
        &self,
        question: LoginQuestion,
    ) -> Result<Vec<Zeroizing<String>>, EndReason> {
        let (prompt, answer) = LoginPrompt::new(question);
        // russh reads nothing while it waits for the answers.
        let hung_up = async {
            self.transport.hung_up().await;
            EndReason::ConnectionLost
        };
        let stop = self.owner.stop;
        let event = SessionEvent::LoginQuestion { stop, prompt };
        answers(self.owner.ask(event, answer, hung_up).await?)
    }

    fn count_rejected_password(&mut self) -> Result<(), EndReason> {
        self.rejected_passwords += 1;
        self.password_reason = PasswordReason::Rejected;
        if self.rejected_passwords == MAX_REJECTED_PASSWORDS {
            return Err(EndReason::AuthenticationRejected);
        }
        Ok(())
    }
}

impl From<Prompt> for HostPrompt {
    fn from(Prompt { prompt, echo }: Prompt) -> Self {
        Self {
            text: plain(&prompt),
            echo,
        }
    }
}

/// Whether the Host wants the password of the user, as opposed to a new one or a
/// one-time password.
fn asks_for_password(prompts: &[HostPrompt]) -> bool {
    match prompts {
        [HostPrompt { text, echo: false }] => text.to_lowercase().starts_with("password"),
        _ => false,
    }
}

fn answers(answer: Option<LoginAnswer>) -> Result<Vec<Zeroizing<String>>, EndReason> {
    match answer {
        Some(LoginAnswer::Answers(answers)) => Ok(answers),
        Some(LoginAnswer::Cancel) => Err(EndReason::ClosedByUser),
        None => Err(EndReason::AuthenticationRejected),
    }
}

fn the_password(answers: Vec<Zeroizing<String>>) -> Zeroizing<String> {
    answers.into_iter().next().unwrap_or_default()
}

/// What russh reports for most methods when the connection is gone. [`refusal`]
/// then finds out why.
fn nothing_left() -> AuthResult {
    AuthResult::Failure {
        remaining_methods: MethodSet::empty(),
        partial_success: false,
    }
}

/// Tells a rejected login from a connection that broke meanwhile, for which
/// russh reports the same.
async fn refusal(connection: Handle<Client>) -> EndReason {
    if connection.is_closed() {
        reason_of(connection.await)
    } else {
        EndReason::AuthenticationRejected
    }
}

/// Why the connection is gone before the login succeeded.
fn reason_of(end: Result<(), ClientError>) -> EndReason {
    match end {
        // The Host has said goodbye, as it does after too many attempts, or has
        // no method left.
        Ok(()) | Err(ClientError::Ssh(russh::Error::NoAuthMethod)) => {
            EndReason::AuthenticationRejected
        }
        Err(error) => {
            tracing::warn!(%error, "the connection broke during the login");
            EndReason::ConnectionLost
        }
    }
}
