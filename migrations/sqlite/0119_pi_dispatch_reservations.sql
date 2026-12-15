-- An issued launch remains uncertain until independently reconciled. No TTL.
CREATE TABLE pi_dispatch_reservations (
    owner_user_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    recipient_digest TEXT NOT NULL CHECK (length(recipient_digest) = 64),
    dispatch_digest TEXT NOT NULL CHECK (length(dispatch_digest) = 64),
    PRIMARY KEY (owner_user_id, operation_id)
);
