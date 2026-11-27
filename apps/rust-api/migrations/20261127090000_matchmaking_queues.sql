-- Matchmaking queues and matches (docs/specs/server.md §5.9).
-- Never edit this file once it is applied (ENG-400): a later change is a new migration.

-- One match a game node runs; result is written by matchmaking.record-result (M7).
-- server_url is the game node's public URL at forming time, so a ticket never needs the directory.
CREATE TABLE matchmaking_matches (
  id uuid PRIMARY KEY,
  mode text NOT NULL,
  region text NOT NULL,
  server_id text NOT NULL,
  server_url text NOT NULL,
  seed bigint NOT NULL,
  status text NOT NULL CHECK (status IN ('live', 'ended', 'aborted')),
  created_at timestamptz NOT NULL DEFAULT now(),
  ended_at timestamptz,
  result jsonb
);

-- One member's place in a queue, then in a match (slot). user_id is a bare uuid like every
-- member id outside the users module (no cross-module foreign key; users registry: Keep).
CREATE TABLE matchmaking_requests (
  id uuid PRIMARY KEY,
  user_id uuid NOT NULL,
  mode text NOT NULL,
  region text NOT NULL,
  status text NOT NULL CHECK (status IN ('queued', 'matched', 'cancelled', 'expired')),
  match_id uuid REFERENCES matchmaking_matches (id),
  slot smallint,
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX matchmaking_requests_one_queued ON matchmaking_requests (user_id) WHERE status = 'queued';
CREATE INDEX matchmaking_requests_queue ON matchmaking_requests (mode, region, created_at) WHERE status = 'queued';
-- Rejoin looks a member up by match.
CREATE INDEX matchmaking_requests_match ON matchmaking_requests (match_id) WHERE match_id IS NOT NULL;
