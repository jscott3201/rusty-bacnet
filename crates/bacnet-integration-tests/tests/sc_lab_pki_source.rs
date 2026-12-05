//! The lab PKI recipes in `docs/sc-check.md` (#2873). The first makes a P-256
//! site, the default. The P-384 and RSA-3072 recipes after it give every key
//! their type and each certificate-signing command its hash, since OpenSSL
//! signs with SHA-256 unless told otherwise. The last makes an ML-DSA-65
//! site (#2872), whose signatures take no hash, and ends by checking its
//! files against the `ml-dsa-required` policy. Each recipe runs alone: every
//! file one of its commands reads, an earlier command of the same recipe
//! wrote.
#![forbid(unsafe_code)]

const GUIDE: &str = include_str!("../../../docs/sc-check.md");

/// One shell command of a recipe, as its words with the quotes removed.
type Command = Vec<String>;

/// The `sh` blocks of a part of the guide, each as its commands.
fn recipes(part: &str) -> Vec<Vec<Command>> {
    part.split("```sh\n")
        .skip(1)
        .map(|rest| {
            let block = rest.split("\n```").next().unwrap();
            block
                .replace("\\\n", " ")
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .map(words)
                .collect()
        })
        .collect()
}

/// A line split as a shell splits it, for the quoting the recipes use.
fn words(line: &str) -> Command {
    let (mut words, mut word, mut quote, mut in_word) = (Vec::new(), String::new(), None, false);
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '\'' || c == '"' => (quote, in_word) = (Some(c), true),
            None if c.is_whitespace() => {
                if std::mem::take(&mut in_word) {
                    words.push(std::mem::take(&mut word));
                }
            }
            None => {
                word.push(c);
                in_word = true;
            }
        }
    }
    assert!(quote.is_none(), "an unclosed quote: {line}");
    if in_word {
        words.push(word);
    }
    words
}

fn value<'a>(command: &'a Command, flag: &str) -> Option<&'a str> {
    let at = command.iter().position(|word| word == flag)?;
    Some(
        command
            .get(at + 1)
            .unwrap_or_else(|| panic!("{flag} without a value")),
    )
}

fn has(command: &Command, flag: &str) -> bool {
    command.iter().any(|word| word == flag)
}

/// What a recipe makes, read from its commands.
#[derive(Debug, Default)]
struct Site {
    /// Each new key: the `-newkey` value and any `-pkeyopt`.
    keys: Vec<String>,
    /// Each certificate signed (`req -x509` or `x509 -req`): its digest flag.
    signatures: Vec<Option<String>>,
    /// Self-signed CAs (`req -x509`).
    cas: usize,
    /// Whether the recipe makes every key it wrote readable by its owner alone.
    protected: bool,
    /// Whether the recipe ends by running `bacnet sc-check` on what it made.
    checked: bool,
    /// The `--sc-authentication` policy that last `sc-check` was given.
    policy: Option<String>,
}

fn read(recipe: &[Command]) -> Site {
    let mut site = Site::default();
    let mut written: Vec<&str> = Vec::new();
    for command in recipe {
        for flag in [
            "-in",
            "-CA",
            "-CAkey",
            "-extfile",
            "--sc-ca",
            "--sc-cert",
            "--sc-key",
        ] {
            if let Some(file) = value(command, flag) {
                assert!(
                    written.contains(&file),
                    "{file} is read before the recipe writes it: {command:?}"
                );
            }
        }
        site.checked = false;
        let digest = || {
            let digests: Vec<&String> = command.iter().filter(|w| w.starts_with("-sha")).collect();
            assert!(digests.len() <= 1, "{command:?}");
            digests.first().map(|d| d.to_string())
        };
        match (command[0].as_str(), command.get(1).map(String::as_str)) {
            ("openssl", Some("req")) => {
                let key = value(command, "-newkey").expect("each request makes its key");
                site.keys.push(match value(command, "-pkeyopt") {
                    Some(option) => format!("{key} {option}"),
                    None => key.to_string(),
                });
                written.extend(value(command, "-keyout"));
                written.extend(value(command, "-out"));
                if has(command, "-x509") {
                    site.cas += 1;
                    site.signatures.push(digest());
                }
            }
            ("openssl", Some("x509")) => {
                assert!(has(command, "-req"), "{command:?}");
                site.signatures.push(digest());
                written.extend(value(command, "-out"));
            }
            ("printf", _) => written.push(value(command, ">").expect("printf writes a file")),
            ("chmod", Some("600")) => {
                let keys: Vec<&str> = written
                    .iter()
                    .copied()
                    .filter(|f| f.ends_with(".key"))
                    .collect();
                assert_eq!(command[2..], keys, "chmod covers every key");
                site.protected = true;
            }
            ("bacnet", _) if has(command, "sc-check") => {
                site.checked = true;
                site.policy = value(command, "--sc-authentication").map(str::to_owned);
            }
            _ => panic!("a command the recipes do not use: {command:?}"),
        }
    }
    site
}

#[test]
fn the_lab_recipes_make_p256_p384_rsa_3072_and_ml_dsa_sites() {
    let section = GUIDE
        .split("\n## A lab PKI with OpenSSL\n")
        .nth(1)
        .and_then(|rest| rest.split("\n## ").next())
        .expect("the guide has the lab recipe");
    let (default, others) = section
        .split_once("\n### P-384 and RSA-3072 sites\n")
        .expect("the lab recipe has the P-384 and RSA-3072 sites");
    let [p256] = &recipes(default)[..] else {
        panic!("one P-256 recipe")
    };
    let (others, ml_dsa) = others
        .split_once("\n### An ML-DSA site\n")
        .expect("the lab recipe has the ML-DSA site, last");
    let [p384, rsa] = &recipes(others)[..] else {
        panic!("a P-384 and an RSA-3072 recipe")
    };
    let [ml_dsa] = &recipes(ml_dsa)[..] else {
        panic!("one ML-DSA recipe")
    };
    for (name, recipe, key, digests) in [
        (
            "P-256",
            p256,
            "ec ec_paramgen_curve:P-256",
            &[None, Some("-sha256")][..],
        ),
        (
            "P-384",
            p384,
            "ec ec_paramgen_curve:P-384",
            &[Some("-sha384")][..],
        ),
        ("RSA-3072", rsa, "rsa:3072", &[Some("-sha256")][..]),
        // ML-DSA signs the message itself: a digest flag would be refused.
        ("ML-DSA-65", ml_dsa, "mldsa65", &[None][..]),
    ] {
        let site = read(recipe);
        // The CA, a node and a hub each get a key; the CA signs all three.
        assert_eq!(site.keys, [key; 3], "{name}");
        assert_eq!(site.cas, 1, "{name}");
        assert_eq!(site.signatures.len(), 3, "{name}");
        for signature in &site.signatures {
            assert!(digests.contains(&signature.as_deref()), "{name}: {site:?}");
        }
        assert!(site.protected, "{name} limits its keys to their owner");
        assert!(site.checked, "{name} ends with sc-check");
        // Only the ML-DSA site is checked against the policy it is for.
        let policy = (name == "ML-DSA-65").then_some("ml-dsa-required");
        assert_eq!(site.policy.as_deref(), policy, "{name}");
    }
}
