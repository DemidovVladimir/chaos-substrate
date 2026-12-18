//! Git and GitHub history collection.

use crate::domain::history::HistoryCommit;
use anyhow::Result;

fn parse_git_log(_bytes: &[u8]) -> Result<Vec<HistoryCommit>> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_records_keep_parents_titles_and_distinct_roles() -> Result<()> {
        let bytes = b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\0bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb cccccccccccccccccccccccccccccccccccccccc\02026-01-02T08:24:00+07:00\02026-01-02T03:12:00Z\0Alice\0Maintainer\0feat: add a route\0";
        let rows = parse_git_log(bytes)?;
        assert_eq!(rows.len(), 1, "the compact Git record must be imported");
        let row = &rows[0];
        assert_eq!(row.parents.len(), 2);
        assert_eq!(row.author_name, "Alice");
        assert_eq!(row.committer_name, "Maintainer");
        assert_eq!(row.title, "feat: add a route");
        assert_eq!(row.authored_at.to_rfc3339(), "2026-01-02T01:24:00+00:00");
        Ok(())
    }
}
