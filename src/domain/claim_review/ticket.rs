//! Separate a verified heading from the assertion before quote-only review.
use super::{sha256_hex, ClaimError, ClaimSource};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(super) struct Attribution {
    // Exact prefix, including delimiters. Together with the remaining claim
    // this identifies the original wording for both review decisions.
    prefix: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    title_sha256: Option<String>,
}

fn issue_key(locator: &str) -> Option<&str> {
    let path = locator.strip_prefix("https://linear.app/")?;
    let mut segments = path.split('/');
    let workspace = segments.next()?;
    if workspace.is_empty()
        || !workspace
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || segments.next()? != "issue"
    {
        return None;
    }
    let key = segments.next()?;
    if let Some(slug) = segments.next() {
        if segments.next().is_some()
            || slug.contains(['?', '#', '\\'])
            || matches!(slug, "." | "..")
            || slug.to_ascii_lowercase().contains("%2e")
        {
            return None;
        }
    }
    let (team, sequence) = key.split_once('-')?;
    (team.bytes().next()?.is_ascii_uppercase()
        && team
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && !sequence.is_empty()
        && sequence.bytes().all(|c| c.is_ascii_digit()))
    .then_some(key)
}

// A title may have team tags followed by a work label, e.g. "[Ops] SKY-2b: …".
// Neither arbitrary words in the title nor the URL slug establish a label.
fn title_label(mut title: &str) -> Option<&str> {
    while let Some(tag) = title.strip_prefix('[') {
        title = tag.split_once(']')?.1.trim_start();
    }
    let (label, _) = title.split_once(": ")?;
    let (name, number) = label.split_once('-')?;
    let digits = number
        .strip_suffix(|c: char| c.is_ascii_lowercase())
        .unwrap_or(number);
    (name.len() >= 2
        && name.bytes().all(|c| c.is_ascii_uppercase())
        && !digits.is_empty()
        && digits.bytes().all(|c| c.is_ascii_digit()))
    .then_some(label)
}

pub(super) fn split(
    source: &ClaimSource,
    title: &str,
    claim: &mut String,
) -> Result<Option<Attribution>, ClaimError> {
    let Some(key) = source.locator.as_deref().and_then(issue_key) else {
        return Ok(None);
    };
    let heading = if let Some(bracketed) = claim.strip_prefix('[') {
        bracketed.split_once("] ")
    } else {
        claim.split_once(": ")
    };
    let Some((label, body)) = heading else {
        return Ok(None);
    };
    let title_sha256 = if label == key {
        None
    } else if title_label(title) == Some(label) {
        Some(sha256_hex(title))
    } else {
        return Ok(None);
    };
    if !body.chars().any(char::is_alphanumeric) {
        return Err(ClaimError::InvalidProposal);
    }
    let prefix = claim.drain(..claim.len() - body.len()).collect();
    Ok(Some(Attribution {
        prefix,
        title_sha256,
    }))
}
