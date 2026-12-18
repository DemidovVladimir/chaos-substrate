-- The source hash identifies exact excerpts and locations. Vectors depend on
-- the actual input, which omits only the generated line-range suffix.
-- convert_to's target is fixed to UTF-8 and a database's encoding is fixed.
create function chaos_embedding_input_hash(header text, body text)
returns text
language sql immutable strict parallel safe
as $$
  select encode(sha256(convert_to(
    regexp_replace(header, E'^(// file: [^\n]*)  L[0-9]+-[0-9]+(\n|$)', '\1\2')
    || E'\n' || body, 'UTF8')), 'hex')
$$;

alter table chunks add column embedding_input_hash text
  generated always as (chaos_embedding_input_hash(header, body)) stored;
