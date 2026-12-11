-- Keep the full event out of indexes: only routing/lookup keys are retained.
-- Sequence resolution must inspect every matching identity, in stable ID order.
CREATE INDEX IF NOT EXISTS messages_group_sequence ON messages(
    peer,json_extract(event,'$.message_seq'),id
) WHERE kind='group';

-- A locally observed nickname can come from any private conversation, including
-- an outgoing message. Index the sender, not peer, and retain the exact predicate.
CREATE INDEX IF NOT EXISTS messages_observed_user ON messages(
    json_extract(event,'$.user_id'),timestamp DESC,id DESC
) WHERE kind='private' AND json_type(event,'$.sender.nickname')='text';
