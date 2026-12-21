//! Exact source-span recovery for reviewed claim candidates.
#[derive(Debug, PartialEq, Eq)]
pub enum ClaimError {
    UnanchoredQuote,
    AmbiguousQuote,
}

// The initial experimental matcher: recover a quote after removing Markdown
// bold markers, retaining the original source offsets.
fn markdown_view(text: &str) -> (String, Vec<usize>) {
    let mut plain = String::new();
    let mut positions = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if text[i..].starts_with("**") {
            i += 2;
            continue;
        }
        let width = text[i..].chars().next().unwrap().len_utf8();
        plain.push_str(&text[i..i + width]);
        positions.extend(i..i + width);
        i += width;
    }
    (plain, positions)
}

pub fn locate_quote(text: &str, quote: &str) -> Result<(usize, usize), ClaimError> {
    if quote.is_empty() {
        return Err(ClaimError::UnanchoredQuote);
    }
    if let Some(start) = text.find(quote) {
        return Ok((start, start + quote.len()));
    }
    let (plain, positions) = markdown_view(text);
    let needle = quote.replace("**", "");
    if needle.is_empty() {
        return Err(ClaimError::UnanchoredQuote);
    }
    let mut matches = plain.match_indices(&needle);
    let (start, _) = matches.next().ok_or(ClaimError::UnanchoredQuote)?;
    if matches.next().is_some() {
        return Err(ClaimError::AmbiguousQuote);
    }
    Ok((positions[start], positions[start + needle.len() - 1] + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_ambiguous_exact_and_overlapping_markdown_matches() {
        assert_eq!(
            locate_quote("same same", "same"),
            Err(ClaimError::AmbiguousQuote)
        );
        assert_eq!(
            locate_quote("a**a**a", "aa"),
            Err(ClaimError::AmbiguousQuote)
        );
    }

    #[test]
    fn recovers_unicode_quote_as_exact_source_bytes_without_changing_dates() {
        let text = "实验 **批准** 七天，12月21日";
        let (start, end) = locate_quote(text, "批准 七天").unwrap();
        assert_eq!(&text[start..end], "批准** 七天");
        assert_eq!(
            locate_quote(text, "批准 七天，12月22日"),
            Err(ClaimError::UnanchoredQuote)
        );
    }
}
