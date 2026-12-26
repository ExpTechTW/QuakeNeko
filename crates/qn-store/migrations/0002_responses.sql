-- qn-store table layout, user_version 2 (docs/STATE.md, "The store").
--
-- The instrument response epochs. qn-engine's `responses` module is the only
-- writer: `ResponseStore` and the `responses` archive codec.

CREATE TABLE response_epochs (
    net         TEXT NOT NULL,
    sta         TEXT NOT NULL,
    loc         TEXT NOT NULL,
    cha         TEXT NOT NULL,
    start_ms    INTEGER NOT NULL,
    end_ms      INTEGER,
    start_s     REAL NOT NULL,
    end_s       REAL,
    format      TEXT NOT NULL,
    source_file TEXT NOT NULL,
    stage_count INTEGER NOT NULL,
    sensitivity REAL,
    input_units TEXT NOT NULL,
    epoch_json  TEXT NOT NULL,   -- the full epoch (qn_dsp::RespEpoch) as JSON
    updated_at  INTEGER NOT NULL, -- unix seconds
    -- 'user': imported from a file, never regenerable.
    -- 'fdsn': downloaded with level=response, can be fetched again.
    origin      TEXT NOT NULL DEFAULT 'user' CHECK (origin IN ('user', 'fdsn')),
    PRIMARY KEY (net, sta, loc, cha, start_ms)
);

CREATE INDEX idx_response_epochs_nslc_start
    ON response_epochs (net, sta, loc, cha, start_ms DESC);

CREATE INDEX idx_response_epochs_nsc
    ON response_epochs (net, sta, cha);
