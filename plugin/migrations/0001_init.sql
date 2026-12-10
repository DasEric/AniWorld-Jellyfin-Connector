-- Requests: the durable intent of one user for one title in one language.
CREATE TABLE requests (
    id BIGSERIAL PRIMARY KEY,
    user_id INTEGER NOT NULL,
    username TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL,
    series_url TEXT NOT NULL,
    source TEXT NOT NULL,
    media_type TEXT NOT NULL,
    selection_label TEXT NOT NULL DEFAULT '',
    episodes JSONB NOT NULL DEFAULT '[]',
    language TEXT NOT NULL,
    subtitle_language TEXT NOT NULL DEFAULT 'none',
    provider TEXT NOT NULL,
    status TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    decided_at TIMESTAMPTZ,
    decided_by TEXT,
    queue_id BIGINT,
    error TEXT,
    preparation_complete BOOLEAN NOT NULL DEFAULT false,
    unavailable_count INTEGER NOT NULL DEFAULT 0,
    attempt_count INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TIMESTAMPTZ,
    lease_until TIMESTAMPTZ,
    submission_key TEXT NOT NULL,
    library JSONB
);
CREATE INDEX requests_user ON requests (user_id, id DESC);
CREATE INDEX requests_status ON requests (status);

-- Titles a user may request: only what search or discover showed that user (30 minutes).
CREATE TABLE grants (
    user_id INTEGER NOT NULL,
    url TEXT NOT NULL,
    source TEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (user_id, url)
);
CREATE INDEX grants_expiry ON grants (expires_at);

-- A shown plan, bound to user, source, URL, subtitles and type (5 minutes).
CREATE TABLE plan_tokens (
    token TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL,
    source TEXT NOT NULL,
    url TEXT NOT NULL,
    subtitle_language TEXT NOT NULL,
    media_type TEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL
);

-- Who owns which Downloader job; never pruned with request history.
CREATE TABLE ownership (
    request_key TEXT PRIMARY KEY,
    owner_id INTEGER NOT NULL,
    instance_id TEXT NOT NULL,
    series_url TEXT NOT NULL,
    source TEXT NOT NULL,
    title TEXT NOT NULL,
    media_type TEXT NOT NULL,
    subtitle_language TEXT NOT NULL DEFAULT 'none'
);
CREATE INDEX ownership_owner ON ownership (owner_id);

-- A delete preview the user confirmed or not yet (2 minutes).
CREATE TABLE delete_previews (
    token TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL,
    admin BOOLEAN NOT NULL,
    title TEXT NOT NULL,
    ids JSONB NOT NULL,
    keys JSONB NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL
);

-- Background deletions; finished ones are kept 15 minutes for the page.
CREATE TABLE delete_jobs (
    id TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL,
    title TEXT NOT NULL,
    ids JSONB NOT NULL,
    keys JSONB NOT NULL,
    state TEXT NOT NULL DEFAULT 'running',
    deleted INTEGER NOT NULL DEFAULT 0,
    conflicts INTEGER NOT NULL DEFAULT 0,
    message TEXT,
    started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at TIMESTAMPTZ
);
