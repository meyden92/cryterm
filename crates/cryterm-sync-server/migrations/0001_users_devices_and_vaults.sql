-- IDs, keys and hashes are raw bytes. What is encrypted is called `sealed`.

CREATE TABLE users (
    id BIGINT PRIMARY KEY GENERATED ALWAYS AS IDENTITY,
    -- Who the user is at the Sign-in Service (`iss` and `sub`)
    issuer TEXT NOT NULL,
    subject TEXT NOT NULL,
    -- NULL until the Sign-in Service gives out one
    refresh_token TEXT,
    -- When the Sign-in Service last confirmed that the user may sign in
    checked_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- The Sign-in Service no longer lets the user in
    blocked BOOLEAN NOT NULL DEFAULT false,
    -- Tries of the Recovery Code since `recovery_attempts_since`
    recovery_attempts INTEGER NOT NULL DEFAULT 0,
    recovery_attempts_since TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (issuer, subject)
);

CREATE TABLE devices (
    -- Chosen by the device
    id BYTEA PRIMARY KEY CHECK (octet_length(id) = 16),
    user_id BIGINT NOT NULL REFERENCES users ON DELETE CASCADE,
    state TEXT NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'approved', 'removed')),
    -- The Vault it was last approved for. NULL means never approved, and only
    -- such a device expires.
    vault_id BYTEA CHECK (octet_length(vault_id) = 16),
    public_key BYTEA NOT NULL CHECK (octet_length(public_key) = 32),
    -- SHA-256
    token_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    unlock_secret BYTEA CHECK (octet_length(unlock_secret) = 32),
    signed_in_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_seen TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- The Removal Notice
    removal_sender BYTEA CHECK (octet_length(removal_sender) = 16),
    removal_sealed BYTEA,
    -- Lets other tables refer to a device of the same user
    UNIQUE (user_id, id),
    CHECK ((state = 'removed') = (unlock_secret IS NULL)),
    CHECK ((removal_sender IS NULL) = (removal_sealed IS NULL))
);

CREATE TABLE vaults (
    user_id BIGINT PRIMARY KEY REFERENCES users ON DELETE CASCADE,
    vault_id BYTEA NOT NULL CHECK (octet_length(vault_id) = 16),
    -- The device that created the Vault and the state it got for that, so that
    -- it can ask again if the answer was lost
    created_by BYTEA NOT NULL CHECK (octet_length(created_by) = 16),
    created_state BYTEA NOT NULL CHECK (octet_length(created_state) = 16),
    state_id BYTEA NOT NULL CHECK (octet_length(state_id) = 16),
    key_number BIGINT NOT NULL,
    key_id BYTEA NOT NULL CHECK (octet_length(key_id) = 16),
    sealed BYTEA NOT NULL,
    recovery_envelope BYTEA NOT NULL,
    -- SHA-256
    recovery_proof_hash BYTEA NOT NULL CHECK (octet_length(recovery_proof_hash) = 32)
);

-- The current Vault key, encrypted for one device each
CREATE TABLE key_wraps (
    device_id BYTEA PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users ON DELETE CASCADE,
    sender BYTEA NOT NULL CHECK (octet_length(sender) = 16),
    sealed BYTEA NOT NULL,
    FOREIGN KEY (user_id, device_id) REFERENCES devices (user_id, id) ON DELETE CASCADE
);

-- Device Approvals, at most one for each new device
CREATE TABLE approvals (
    device_id BYTEA PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users ON DELETE CASCADE,
    -- The approved device that answered first
    approver BYTEA,
    started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (user_id, device_id) REFERENCES devices (user_id, id) ON DELETE CASCADE,
    FOREIGN KEY (user_id, approver) REFERENCES devices (user_id, id) ON DELETE CASCADE
);

CREATE TABLE approval_messages (
    device_id BYTEA NOT NULL REFERENCES approvals ON DELETE CASCADE,
    sequence INTEGER NOT NULL,
    user_id BIGINT NOT NULL REFERENCES users ON DELETE CASCADE,
    sender BYTEA NOT NULL CHECK (octet_length(sender) = 16),
    body BYTEA NOT NULL,
    PRIMARY KEY (device_id, sequence)
);

-- Sign-ins that have begun but are not completed
CREATE TABLE sign_ins (
    -- Sent to the Sign-in Service as `state`
    id BYTEA PRIMARY KEY,
    started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- From the app: where it waits, its own `state`, and the SHA-256 of the
    -- verifier it has to show in the end
    port INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535),
    app_state TEXT NOT NULL,
    challenge BYTEA NOT NULL,
    -- The known device that wants to unlock, as named by the browser
    device_id BYTEA CHECK (octet_length(device_id) = 16),
    -- For the Sign-in Service
    nonce TEXT NOT NULL,
    pkce_verifier TEXT NOT NULL,
    -- Whether a refresh token was asked for
    offline_access BOOLEAN NOT NULL,
    -- NULL until the Sign-in Service has said who the user is
    user_id BIGINT REFERENCES users ON DELETE CASCADE,
    -- SHA-256 of the one-time code for the app
    code_hash BYTEA UNIQUE CHECK (octet_length(code_hash) = 32),
    code_issued_at TIMESTAMPTZ,
    CHECK ((user_id IS NULL) = (code_hash IS NULL)),
    CHECK ((user_id IS NULL) = (code_issued_at IS NULL))
);

-- Postgres has no index for the referring side of a foreign key. Lookups by
-- user in `devices` use its unique constraint.
CREATE INDEX ON key_wraps (user_id);
CREATE INDEX ON approvals (user_id);
CREATE INDEX ON approval_messages (user_id);
CREATE INDEX ON sign_ins (user_id);
