//! Identifier recognition and normalisation, and the identifiers a library item carries.
//!
//! Pure functions: no I/O. An identifier is recognised locally before any request, so unrecognised
//! text never reaches the translation server (`design.md` D2). The same rules find the identifiers
//! of library items for enrichment (D5) and duplicate detection (D4).

use std::fmt;

use serde_json::Value;

/// A recognised, normalised identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Identifier {
    /// Lower-cased `10.<registrant>/<suffix>`.
    Doi(String),
    /// ISBN-10 or ISBN-13 digits (an ISBN-10 may end in `X`), checksum verified.
    Isbn(String),
    /// PubMed ID, 1-8 digits.
    Pmid(String),
    /// arXiv ID, new (`1706.03762`) or old (`hep-th/9901001`) style, with a version suffix only if given.
    Arxiv(String),
}

/// DOI prefix of the DOIs DataCite registers for arXiv preprints.
const ARXIV_DOI_PREFIX: &str = "10.48550/arxiv.";

impl Identifier {
    /// Recognises and normalises one identifier; `None` for anything else.
    ///
    /// Accepted: DOIs (bare, `doi:`, `https://doi.org/…`, `dx.doi.org`), arXiv IDs (bare,
    /// `arXiv:`, `arxiv.org/abs|pdf` URLs), ISBN-10/13 (hyphens and spaces allowed, checksum
    /// verified, optional `ISBN` prefix) and PMIDs (`PMID:` or 1-8 bare digits).
    pub(crate) fn parse(input: &str) -> Option<Self> {
        let input = input.trim();
        if input.is_empty() {
            return None;
        }
        parse_doi(input)
            .map(Self::Doi)
            .or_else(|| parse_arxiv(input).map(Self::Arxiv))
            .or_else(|| parse_isbn(input).map(Self::Isbn))
            .or_else(|| parse_pmid(input).map(Self::Pmid))
    }

    /// `doi`, `isbn`, `pmid` or `arxiv`.
    pub(crate) const fn kind(&self) -> &'static str {
        match self {
            Self::Doi(_) => "doi",
            Self::Isbn(_) => "isbn",
            Self::Pmid(_) => "pmid",
            Self::Arxiv(_) => "arxiv",
        }
    }

    /// The normalised value, which is also the translation-server query and the library search
    /// text. The server reads bare digits as a PMID (it rejects a `PMID:` prefix).
    pub(crate) fn value(&self) -> &str {
        match self {
            Self::Doi(value) | Self::Isbn(value) | Self::Pmid(value) | Self::Arxiv(value) => value,
        }
    }

    /// The text a library search looks for: the value, an arXiv ID without its version.
    pub(crate) fn search_text(&self) -> &str {
        match self {
            Self::Arxiv(id) => strip_version(id),
            other => other.value(),
        }
    }

    /// The form two identifiers of the same work share: ISBNs as ISBN-13, arXiv IDs without a
    /// version suffix, and an arXiv DataCite DOI as its arXiv ID.
    pub(crate) fn canonical(&self) -> Self {
        match self {
            Self::Isbn(digits) => Self::Isbn(isbn13(digits)),
            Self::Arxiv(id) => Self::Arxiv(strip_version(id).to_owned()),
            Self::Doi(doi) => match doi.strip_prefix(ARXIV_DOI_PREFIX) {
                Some(id) => Self::Arxiv(strip_version(id).to_owned()),
                None => self.clone(),
            },
            Self::Pmid(_) => self.clone(),
        }
    }

    /// Whether both name the same work (see [`Self::canonical`]).
    pub(crate) fn same_work(&self, other: &Self) -> bool {
        self.canonical() == other.canonical()
    }
}

impl fmt::Display for Identifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.kind(), self.value())
    }
}

fn strip_prefix_ci<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    let head = input.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &input[prefix.len()..])
}

/// Strips `http(s)://` and an optional `www.` and returns the rest if it starts with one of `hosts`.
fn strip_url<'a>(input: &'a str, hosts: &[&str]) -> Option<&'a str> {
    let rest = strip_prefix_ci(input, "https://").or_else(|| strip_prefix_ci(input, "http://"))?;
    let rest = strip_prefix_ci(rest, "www.").unwrap_or(rest);
    hosts.iter().find_map(|host| strip_prefix_ci(rest, host))
}

/// Decodes `%XX` escapes (DOIs in URLs are often percent-encoded); invalid escapes stay as they are.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let hex = |offset: usize| bytes.get(index + offset).and_then(|byte| char::from(*byte).to_digit(16));
        match (bytes[index], hex(1), hex(2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                index += 3;
            }
            (byte, ..) => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_owned())
}

fn parse_doi(input: &str) -> Option<String> {
    let body = strip_url(input, &["doi.org/", "dx.doi.org/"])
        .map(percent_decode)
        .or_else(|| strip_prefix_ci(input, "doi:").map(|rest| rest.trim().to_owned()))
        .unwrap_or_else(|| input.to_owned());
    let (prefix, suffix) = body.split_once('/')?;
    let registrant = prefix.strip_prefix("10.")?;
    let valid = !registrant.is_empty()
        && registrant.split('.').all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        && !suffix.is_empty()
        && !body.chars().any(char::is_whitespace);
    valid.then(|| body.to_lowercase())
}

fn strip_version(id: &str) -> &str {
    match id.rfind('v') {
        Some(at) if at > 0 && id[at + 1..].bytes().all(|byte| byte.is_ascii_digit()) && id.len() > at + 1 => &id[..at],
        _ => id,
    }
}

fn is_new_arxiv(id: &str) -> bool {
    let id = strip_version(id);
    let Some((year_month, number)) = id.split_once('.') else {
        return false;
    };
    year_month.len() == 4
        && year_month.bytes().all(|byte| byte.is_ascii_digit())
        && (4..=5).contains(&number.len())
        && number.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_old_arxiv(id: &str) -> bool {
    let id = strip_version(id);
    let Some((archive, number)) = id.split_once('/') else {
        return false;
    };
    let (subject, class) = archive.split_once('.').unwrap_or((archive, ""));
    !subject.is_empty()
        && subject.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'-')
        && (class.is_empty() || (class.len() == 2 && class.bytes().all(|byte| byte.is_ascii_uppercase())))
        && number.len() == 7
        && number.bytes().all(|byte| byte.is_ascii_digit())
}

fn parse_arxiv(input: &str) -> Option<String> {
    let id = if let Some(rest) = strip_url(input, &["arxiv.org/abs/", "arxiv.org/pdf/", "export.arxiv.org/abs/"]) {
        let rest = rest.split(['?', '#']).next().unwrap_or(rest).trim_end_matches('/');
        rest.strip_suffix(".pdf").unwrap_or(rest)
    } else {
        strip_prefix_ci(input, "arxiv:").map_or(input, str::trim)
    };
    (is_new_arxiv(id) || is_old_arxiv(id)).then(|| id.to_owned())
}

/// The ISBN-13 of a valid ISBN-10 or ISBN-13 (digits only).
fn isbn13(digits: &str) -> String {
    if digits.len() != 10 {
        return digits.to_owned();
    }
    let body = format!("978{}", &digits[..9]);
    let sum: u32 = body
        .bytes()
        .enumerate()
        .map(|(index, byte)| {
            u32::from(byte - b'0')
                * if index % 2 == 0 {
                    1
                } else {
                    3
                }
        })
        .sum();
    format!("{body}{}", (10 - sum % 10) % 10)
}

fn valid_isbn(digits: &str) -> bool {
    let bytes = digits.as_bytes();
    match bytes.len() {
        10 => {
            let value = |index: usize, byte: u8| match byte {
                b'0'..=b'9' => Some(u32::from(byte - b'0')),
                b'X' if index == 9 => Some(10),
                _ => None,
            };
            let values: Option<Vec<u32>> = bytes.iter().enumerate().map(|(index, &byte)| value(index, byte)).collect();
            values.is_some_and(|values| {
                values.iter().enumerate().map(|(index, value)| (10 - index as u32) * value).sum::<u32>() % 11 == 0
            })
        }
        13 => {
            (digits.starts_with("978") || digits.starts_with("979"))
                && bytes.iter().all(u8::is_ascii_digit)
                && bytes
                    .iter()
                    .enumerate()
                    .map(|(index, byte)| {
                        u32::from(byte - b'0')
                            * if index % 2 == 0 {
                                1
                            } else {
                                3
                            }
                    })
                    .sum::<u32>()
                    % 10
                    == 0
        }
        _ => false,
    }
}

fn parse_isbn(input: &str) -> Option<String> {
    let body = strip_prefix_ci(input, "isbn").map_or(input, |rest| rest.trim_start_matches([':', ' ', '-']));
    if body.chars().any(|c| !(c.is_ascii_digit() || matches!(c, 'x' | 'X' | '-' | ' '))) {
        return None;
    }
    let digits: String = body.chars().filter(|c| !matches!(c, '-' | ' ')).map(|c| c.to_ascii_uppercase()).collect();
    valid_isbn(&digits).then_some(digits)
}

fn parse_pmid(input: &str) -> Option<String> {
    let digits = strip_prefix_ci(input, "pmid:").map_or(input, str::trim);
    ((1..=8).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| digits.trim_start_matches('0').to_owned())
        .filter(|digits| !digits.is_empty())
}

/// The value of an `extra` line `Key: value` (case-insensitive key), for each such line.
fn extra_values<'a>(extra: &'a str, key: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    extra.lines().filter_map(move |line| {
        let (name, value) = line.split_once(':')?;
        name.trim().eq_ignore_ascii_case(key).then(|| value.trim())
    })
}

/// The identifiers a library item (its `data` JSON) carries, in the order enrichment tries them
/// (`design.md` D5): `DOI`, an `extra` `DOI:` line, every valid `ISBN` value, the arXiv ID
/// (`archiveID`, an `extra` `arXiv:` line, an arxiv.org `url`), an `extra` `PMID:` line, a doi.org
/// `url`. Duplicates are kept out.
pub(crate) fn identifiers_of(data: &Value) -> Vec<Identifier> {
    let text = |field: &str| data.get(field).and_then(Value::as_str).unwrap_or_default();
    let extra = text("extra");
    let url = text("url");
    let mut found: Vec<Identifier> = Vec::new();
    let mut push = |identifier: Option<Identifier>| {
        if let Some(identifier) = identifier.filter(|identifier| !found.contains(identifier)) {
            found.push(identifier);
        }
    };
    push(parse_doi(text("DOI")).map(Identifier::Doi));
    for value in extra_values(extra, "DOI") {
        push(parse_doi(value).map(Identifier::Doi));
    }
    for value in text("ISBN").split([' ', ',', ';']).filter(|value| !value.is_empty()) {
        push(parse_isbn(value).map(Identifier::Isbn));
    }
    push(parse_arxiv(text("archiveID")).map(Identifier::Arxiv));
    for value in extra_values(extra, "arXiv") {
        // `arXiv:1706.03762 [cs.CL]`: the ID is the first word.
        push(parse_arxiv(value.split_whitespace().next().unwrap_or_default()).map(Identifier::Arxiv));
    }
    push(parse_arxiv(url).map(Identifier::Arxiv));
    for value in extra_values(extra, "PMID") {
        push(parse_pmid(value).map(Identifier::Pmid));
    }
    if strip_url(url, &["doi.org/", "dx.doi.org/"]).is_some() {
        push(parse_doi(url).map(Identifier::Doi));
    }
    found
}

/// Whether the library item carries an identifier of the same work as any of `identifiers` (D4).
pub(crate) fn carries_any(data: &Value, identifiers: &[Identifier]) -> bool {
    identifiers_of(data).iter().any(|own| identifiers.iter().any(|wanted| own.same_work(wanted)))
}

/// Compares two ISBN field values as sets of ISBN-13s, ignoring hyphens, spaces and order; `None`
/// when either holds no valid ISBN.
pub(crate) fn same_isbns(left: &str, right: &str) -> Option<bool> {
    let set = |value: &str| {
        let mut isbns: Vec<String> = value
            .split([' ', ',', ';'])
            .filter(|value| !value.is_empty())
            .filter_map(parse_isbn)
            .map(|digits| isbn13(&digits))
            .collect();
        isbns.sort();
        isbns.dedup();
        (!isbns.is_empty()).then_some(isbns)
    };
    Some(set(left)? == set(right)?)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn parsed(input: &str) -> Option<String> {
        Identifier::parse(input).map(|identifier| identifier.to_string())
    }

    #[test]
    fn dois_in_every_accepted_form_normalise_to_lower_case() {
        for input in [
            "10.2307/4486062",
            "doi:10.2307/4486062",
            "DOI: 10.2307/4486062",
            "https://doi.org/10.2307/4486062",
            "http://dx.doi.org/10.2307/4486062",
            "https://doi.org/10.2307%2F4486062",
            "  10.2307/4486062 ",
        ] {
            assert_eq!(parsed(input).as_deref(), Some("doi:10.2307/4486062"), "{input}");
        }
        assert_eq!(parsed("10.1109/CVPR.2016.90").as_deref(), Some("doi:10.1109/cvpr.2016.90"));
        assert_eq!(parsed("10.1000.10/abc").as_deref(), Some("doi:10.1000.10/abc"));
        for input in ["10./x", "10.abc/x", "10.1000/", "11.1000/x", "10.1000/a b"] {
            assert_eq!(parsed(input), None, "{input}");
        }
    }

    #[test]
    fn isbns_need_a_valid_checksum() {
        assert_eq!(parsed("9780262033848").as_deref(), Some("isbn:9780262033848"));
        assert_eq!(parsed("978-0-262-03384-8").as_deref(), Some("isbn:9780262033848"));
        assert_eq!(parsed("ISBN 978 0 262 03384 8").as_deref(), Some("isbn:9780262033848"));
        assert_eq!(parsed("0262033844").as_deref(), Some("isbn:0262033844"));
        assert_eq!(parsed("0-8044-2957-x").as_deref(), Some("isbn:080442957X"));
        // Wrong check digits: neither an ISBN nor (too long) a PMID.
        assert_eq!(parsed("9780262033849"), None);
        assert_eq!(parsed("0262033845"), None);
        assert_eq!(isbn13("0262033844"), "9780262033848");
    }

    #[test]
    fn pmids_are_prefixed_or_short_bare_digits() {
        assert_eq!(parsed("30044970").as_deref(), Some("pmid:30044970"));
        assert_eq!(parsed("PMID: 30044970").as_deref(), Some("pmid:30044970"));
        assert_eq!(parsed("pmid:7").as_deref(), Some("pmid:7"));
        assert_eq!(parsed("123456789"), None, "nine digits are neither");
        assert_eq!(parsed("PMID:"), None);
        assert_eq!(parsed("0"), None);
    }

    #[test]
    fn arxiv_ids_in_both_styles_keep_a_given_version() {
        for input in [
            "1706.03762",
            "arXiv:1706.03762",
            "arxiv: 1706.03762",
            "https://arxiv.org/abs/1706.03762",
            "http://arxiv.org/pdf/1706.03762.pdf",
            "https://www.arxiv.org/abs/1706.03762/",
        ] {
            assert_eq!(parsed(input).as_deref(), Some("arxiv:1706.03762"), "{input}");
        }
        assert_eq!(parsed("1706.03762v5").as_deref(), Some("arxiv:1706.03762v5"));
        assert_eq!(parsed("arXiv:2101.01234v2").as_deref(), Some("arxiv:2101.01234v2"));
        assert_eq!(parsed("hep-th/9901001").as_deref(), Some("arxiv:hep-th/9901001"));
        assert_eq!(parsed("arXiv:math.GT/0309136").as_deref(), Some("arxiv:math.GT/0309136"));
        assert_eq!(parsed("1706.037"), None);
    }

    #[test]
    fn unrecognised_text_is_rejected() {
        for input in ["", "   ", "nonsense-identifier", "Attention is all you need", "https://example.org/paper"] {
            assert_eq!(parsed(input), None, "{input}");
        }
    }

    #[test]
    fn the_same_work_is_recognised_across_forms() {
        let id = |input: &str| Identifier::parse(input).expect(input);
        assert!(id("0262033844").same_work(&id("978-0-262-03384-8")));
        assert!(id("1706.03762v5").same_work(&id("arXiv:1706.03762")));
        assert!(id("10.48550/arXiv.1706.03762").same_work(&id("1706.03762")));
        assert!(!id("10.2307/4486062").same_work(&id("10.2307/4486063")));
    }

    #[test]
    fn library_items_yield_identifiers_in_enrichment_order() {
        let item = json!({
            "url": "https://doi.org/10.1000/from-url",
            "extra": "PMID: 123\narXiv: 1706.03762 [cs.CL]\nDOI: 10.1000/FROM-EXTRA",
            "ISBN": "978-0-262-03384-8, 0262533057 invalid",
            "archiveID": "arXiv:1706.03762",
            "DOI": "",
        });
        let found: Vec<String> = identifiers_of(&item).iter().map(ToString::to_string).collect();
        assert_eq!(
            found,
            [
                "doi:10.1000/from-extra",
                "isbn:9780262033848",
                "isbn:0262533057",
                "arxiv:1706.03762",
                "pmid:123",
                "doi:10.1000/from-url"
            ]
        );
        assert_eq!(identifiers_of(&json!({"DOI": "10.1/x"}))[0].to_string(), "doi:10.1/x");
        assert!(identifiers_of(&json!({"title": "No identifiers", "url": "https://example.org"})).is_empty());
        let arxiv_url = json!({"url": "http://arxiv.org/abs/1706.03762v5"});
        assert_eq!(identifiers_of(&arxiv_url)[0].to_string(), "arxiv:1706.03762v5");
    }

    #[test]
    fn duplicates_match_identifier_fields_extra_lines_and_urls() {
        let wanted = |input: &str| vec![Identifier::parse(input).expect(input)];
        assert!(carries_any(&json!({"DOI": "10.2307/4486062"}), &wanted("https://doi.org/10.2307/4486062")));
        assert!(carries_any(&json!({"extra": "DOI: 10.2307/4486062"}), &wanted("10.2307/4486062")));
        assert!(carries_any(&json!({"ISBN": "978-0-262-03384-8"}), &wanted("0262033844")));
        assert!(carries_any(&json!({"url": "https://arxiv.org/abs/1706.03762v7"}), &wanted("1706.03762")));
        assert!(carries_any(&json!({"extra": "PMID: 30044970"}), &wanted("30044970")));
        assert!(!carries_any(&json!({"title": "10.2307/4486062"}), &wanted("10.2307/4486062")));
    }

    #[test]
    fn isbn_sets_compare_without_hyphens_or_order() {
        assert_eq!(same_isbns("9780262033848 9780262533058", "978-0-262-53305-8, 0262033844"), Some(true));
        assert_eq!(same_isbns("9780262033848", "9780262033848 9780262533058"), Some(false));
        assert_eq!(same_isbns("n/a", "9780262033848"), None);
    }
}
