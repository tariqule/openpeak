//! Hides known secret formats in anything that leaves the vault: handoffs, exports, logs.
//! Patterns are adapted from gitleaks (MIT). This cannot catch every secret.
use std::sync::LazyLock;

use regex::Regex;

static RULES: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
    [
        ("private key", r"-----BEGIN[ A-Z0-9_-]{0,100}PRIVATE KEY(?: BLOCK)?-----[\s\S]*?(?:-----END[ A-Z0-9_-]{0,100}PRIVATE KEY(?: BLOCK)?-----|\z)"),
        ("AWS key", r"\b(?:AKIA|ASIA|ABIA|ACCA)[A-Z2-7]{16}\b"),
        ("GitHub token", r"\b(?:gh[pousr]_[0-9A-Za-z]{36,}|github_pat_\w{82})\b"),
        ("GitLab token", r"\bglpat-[\w-]{20,}"),
        ("AI provider key", r"\bsk-(?:ant-|proj-|svcacct-|or-)?[A-Za-z0-9_-]{20,}"),
        ("Stripe key", r"\b(?:sk|rk|whsec)_(?:test_|live_|prod_)?[A-Za-z0-9]{16,}"),
        ("Slack token", r"\bxox[abeoprs]-[0-9A-Za-z-]{10,}"),
        ("Google key", r"\bAIza[\w-]{35}"),
        ("npm token", r"\bnpm_[A-Za-z0-9]{36}\b"),
        ("JWT", r"\bey[A-Za-z0-9_-]{15,}\.ey[A-Za-z0-9_-]{15,}\.[A-Za-z0-9_-]{10,}"),
        ("login in URL", r"\b[a-z][a-z0-9+.-]*://[^\s/:@]+:[^\s/@]{3,}@"),
        ("bearer token", r"(?i)\bbearer\s+[A-Za-z0-9._~+/-]{20,}=*"),
        ("password", r#"(?i)\b(?:password|passphrase|passwd|passcode)\b[\w ]{0,20}[\s:=]+[`"'][^\s`"']*[\d!@#$%^&*][^\s`"']*[`"']"#),
        ("password", r"(?i)\b(?:password|passphrase|passwd|passcode)\s+(?:is|was)\s+[^\s\d]*\d[^\s]{2,}"),
        ("secret value", r#"(?i)\b[\w-]*(?:api[_-]?key|secret|token|passwd|password)[\w-]*["']?\s*[:=]\s*["']?[^\s"',;]{8,}"#),
    ]
    .map(|(name, re)| (name, Regex::new(re).expect("valid pattern")))
    .into()
});

/// Returns the safe text and how many values were hidden.
pub fn redact(text: &str) -> (String, usize) {
    let (mut out, mut hidden) = (text.to_owned(), 0);
    for (name, re) in RULES.iter() {
        let n = re.find_iter(&out).count();
        if n > 0 {
            hidden += n;
            out = re.replace_all(&out, format!("[hidden: {name}]")).into_owned();
        }
    }
    (out, hidden)
}

#[cfg(test)]
mod tests {
    #[test]
    fn hides_secrets_and_leaves_prose() {
        let text = format!(
            "use sk-ant-{} and AWS_SECRET_ACCESS_KEY={} or postgres://u:hunter22@db/x",
            "a1".repeat(20),
            "abcd1234".repeat(2)
        );
        let (out, n) = super::redact(&text);
        assert_eq!(n, 3, "{out}");
        assert!(!out.contains("hunter22") && !out.contains("abcd1234") && !out.contains("a1a1"));
        for said in [
            "keystore password is `hunter2-FAKE` for the demo",
            "must use the password 'hunter2-FAKE'",
            "the password is hunter2FAKE now",
        ] {
            assert!(!super::redact(said).0.contains("hunter2"), "{said}");
        }
        for prose in [
            "The token budget is small, and the password field needs a label.",
            "The password is stored in the keychain.",
            "Set the password `minlength` attribute.",
        ] {
            assert_eq!(super::redact(prose), (prose.into(), 0));
        }
    }
}
