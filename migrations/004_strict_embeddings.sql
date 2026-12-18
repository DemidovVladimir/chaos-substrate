-- Old Ollama embeddings may have silently truncated their inputs. They have
-- a different storage model id from strict embeddings. Mark affected repos
-- incomplete so their next add/reindex indexes under the new model identity,
-- retaining old vectors for rollback until the replacement is published.
update repositories r set worktree_paths = null
where exists (
    select 1 from chunks c join embeddings e on e.chunk_id = c.id
    where c.repo_id = r.id and e.provider = 'ollama'
) or exists (
    select 1 from communities c
    where c.repo_id = r.id and c.summary_provider = 'ollama'
);
