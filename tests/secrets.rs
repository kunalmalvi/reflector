//! Credentials never reach disk or injected text, and finding them takes linear time.

mod common;

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use common::{Env, Session};
use reflector::detect::detect_correction;
use reflector::rules::validate_rule;
use reflector::text::{clip, redact, redact_clip, strip_quotes, tokenize};
use serde_json::{json, Value};

/// Assembled at run time so secret scanners do not flag this file.
fn join(prefix: &str, rest: &str) -> String {
    format!("{prefix}{rest}")
}

const PW: &str = "s3cretPassw0rd";

#[test]
fn credentials_in_every_spelling_are_redacted() {
    let long = "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6";
    let cases: Vec<(String, String)> = [
        // Code and config.
        (format!("'password' => '{PW}',"), PW),
        (format!("password := \"{PW}\""), PW),
        (format!("if password == \"{PW}\":"), PW),
        (format!("if (password === '{PW}') {{"), PW),
        (format!("var password string = \"{PW}\""), PW),
        (format!("$config['password'] = '{PW}';"), PW),
        (format!("os.environ[\"DB_PASSWORD\"] = \"{PW}\""), PW),
        (
            format!("curl -d \"{{\\\"password\\\": \\\"{PW}\\\"}}\" https://x.test"),
            PW,
        ),
        (format!("password=\"correct horse {PW}"), PW),
        (format!("SMTP_PASS={PW}"), PW),
        (format!("password={}:{PW}", "x".repeat(199)), PW),
        (format!("password=my_secret_{PW}"), PW),
        (format!("GPG_PASSPHRASE={PW}"), PW),
        (format!("DB_PASS: {PW}"), PW),
        // Command lines.
        (format!("curl -u admin:{PW} https://x.test"), PW),
        (format!("curl -sS 'https://x.test/?a=1&b=2' --user \"admin:{PW}\""), PW),
        (format!("curl -uadmin:{PW} https://x.test"), PW),
        (format!("curl https://x.test \\\n  -u admin:{PW}"), PW),
        (format!("mysql -u root -p{PW} app"), PW),
        (format!("mysqldump -h db -p'{PW}' app > dump.sql"), PW),
        (format!("sshpass -p {PW} ssh host"), PW),
        (format!("sshpass -p'{PW}' scp a host:"), PW),
        (format!("login failed: machine github.com login me password {PW}"), PW),
        (format!("machine api.example.com\n  login me\n  password {PW}\n"), PW),
        (format!("tool --db-password {PW}"), PW),
        (format!("tool --password \"{PW}"), PW),
        // URLs.
        (format!("postgres://app:aB3/{PW}@db/x"), PW),
        (format!("postgres://app:p@{PW}@db/x"), PW),
        (format!("redis://:{PW}@cache:6379"), PW),
        (format!("https://maps.example.com/api?key={PW}&zoom=3"), PW),
        (format!("https://a.blob.core.windows.net/c/b?sv=1&sig={PW}%3D"), PW),
        (
            format!("AccountName=a;AccountKey={PW}{PW}==;EndpointSuffix=core.windows.net"),
            PW,
        ),
        // Tokens known by their shape.
        (join("token is ya29.", long), long),
        (join("dckr_pat_", long), long),
        (join("shpat_", long), long),
        (join("https://api.telegram.org/bot123456789:AA", long), long),
        (
            join("Authorization: token ", "abcdefghijklmnopqrstuvwxyzABCDEF"),
            "abcdefghijklmnopqrst",
        ),
        (join("Authorization: token ", "abcdefghijklmnop"), "abcdefghijklmnop"),
        (join("Authorization: Basic ", "dXNlcjpwYXNzd29yZA=="), "dXNlcjpwYXNz"),
    ]
    .into_iter()
    .map(|(text, secret)| (text, secret.to_owned()))
    .collect();
    let leaked: Vec<String> = cases
        .iter()
        .filter(|(text, secret)| redact(text).contains(secret.as_str()))
        .map(|(text, _)| format!("{text:?} -> {:?}", redact(text)))
        .collect();
    assert!(leaked.is_empty(), "not redacted:\n{}", leaked.join("\n"));
    // Redacting twice changes nothing: stored text is read back and redacted again.
    for (text, _) in &cases {
        let once = redact(text);
        assert_eq!(redact(&once), once, "{text}");
    }
    assert_eq!(
        redact("postgres://u:p@ss/w0rd@db:5432/x"),
        "postgres://u:[redacted]@db:5432/x"
    );
    assert_eq!(
        redact("https://u:hunter2@registry.example.com/@scope/pkg"),
        "https://u:[redacted]@registry.example.com/@scope/pkg"
    );
}

#[test]
fn ordinary_text_stays_as_written() {
    for text in [
        "ssh -p 8080 host",
        "docker run -p 8080:80 -p3306:3306 mysql:8",
        "mkdir -p dir && mysql -p app_db",
        "mysql -h db -P 3306 -u root -p",
        "sshpass -p \"$SSHPASS\" ssh -p 22 host",
        "docker run -u 1000:1000 alpine id",
        "curl -u \"$USER:$TOKEN\" https://x.test",
        "curl -u 1000:1000 https://x.test",
        "curl --user-agent \"Mozilla/5.0\" https://x.test",
        "author = \"Jane\"",
        "In code review: the key: value pairs are unsorted.",
        "Use `{ key: value }` and sort by ?key=name&page=2",
        "http://localhost:5173/@vite/client and http://127.0.0.1:8000/a?email=a@b.com",
        "git clone ssh://git@github.com:22/org/repo.git",
        "pip install git+https://github.com/org/repo@v1.2.3",
        "max_tokens=4096, total_tokens: 1234",
        "tokenizer = AutoTokenizer.from_pretrained(name)",
        "token = os.getenv(\"GITHUB_TOKEN\")",
        "password = os.environ[\"DB_PASSWORD\"]",
        "const apiKey = process.env.API_KEY;",
        "export GITHUB_TOKEN=$GITHUB_TOKEN",
        "PASSWORD=${DB_PASSWORD} make deploy",
        "Set password: <your-password> in the file",
        "struct Login { password: String, token: Option<String> }",
        "def login(user: str, password: str) -> bool:",
        "permissions: id-token: write",
        "secrets: inherit",
        "PWD=/home/dev/project",
        "the password reset email",
        "explain basic authentication and basic JavaScript",
        "Authorization: Basic authentication failed",
        "When a command fails with `auth: always` set, check the config.",
        "all tests pass: 12 passed",
        "static TOKEN_PATTERNS: LazyLock<Vec<Re>> = LazyLock::new(Vec::new);",
        "GH_TOKEN: ${{ github.token }}",
        "{\"cached_tokens\": 0, \"reasoning_tokens\": 12}",
        "self._auth_challenge_count = 0",
        "authority = proxy",
        "password_mgr = HTTPPasswordMgr()",
        "auth = base64.b64encode(raw).decode(\"ascii\")",
        "headers = {\"Authorization\": f\"token {GITHUB_TOKEN}\"}",
        "API_KEY=your_api_key_here",
    ] {
        assert_eq!(redact(text), text);
    }
}

#[test]
fn redaction_takes_linear_time() {
    let chunks = [
        "author=ab&",
        "authorization:",
        "authorization: bearer ",
        "bearer ",
        "--token ",
        "--password \"",
        "password=",
        "password='",
        "password=\\\"",
        "password: string=",
        "?key=a",
        "a://b:",
        "a://b:@",
        "a://b:a://b:@",
        "curl -u a:",
        "curl a ",
        "mysql -p",
        "mysql a ",
        "sshpass -p ",
        "machine a.b password ",
        "login a password ",
        "\npassword a",
        "auth",
        "1234567890:AA",
    ];
    for chunk in chunks {
        let text = chunk.repeat(200_000 / chunk.len());
        let started = Instant::now();
        redact(&text);
        // Debug builds are many times slower than the shipped binary; quadratic code took minutes.
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{chunk:?} took {:?}",
            started.elapsed()
        );
    }
}

#[test]
fn a_long_prompt_is_cut_without_losing_a_secret_across_the_cut() {
    let env = Env::new();
    let s = env.session("s1");
    // The secret straddles the 600 characters kept of a prompt.
    let prompt = format!(
        "no, that is wrong. {}password={PW}{PW} {}",
        "word ".repeat(114),
        "more words ".repeat(30_000)
    );
    let started = Instant::now();
    s.prompt(&prompt);
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    let state = s.state();
    assert!(state.last_prompt.text.chars().count() <= 600);
    assert!(state.last_prompt.text.contains("password="));
    assert!(!state.last_prompt.text.contains("s3cret"), "{}", state.last_prompt.text);
    assert!(!everything_on_disk(&env).contains("s3cret"));
}

/// Only the two ends of a huge output are read, and no secret near a cut gets through.
#[test]
fn a_huge_output_is_cut_down_before_it_is_scanned() {
    let secret = format!("password={PW}{PW}");
    let line = "2026-01-01 INFO request handled\n";
    // Around each place where an end is cut, on lines and in one long line.
    for filler in [line, "word "] {
        for at in [0, 19_960, 20_000, 39_960, 40_000, 40_040] {
            let pad = filler.repeat(1 + at / filler.len());
            let big = filler.repeat(3_000_000 / filler.len());
            for text in [
                format!("{}{secret} {big}", &pad[..at]),
                format!("{big}{secret} {}", &pad[..at]),
            ] {
                let started = Instant::now();
                let kept = redact_clip(&text);
                assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
                assert!(!kept.contains("s3cret"), "{filler:?} at {at}");
                assert!(kept.chars().count() <= 40_001);
            }
        }
    }
    // A private key longer than what is kept goes, wherever it begins.
    let key: String = (0..1_500).map(|i| format!("{PW}{PW}{PW}{PW}{i}\n")).collect();
    let block = format!("-----BEGIN PGP PRIVATE KEY BLOCK-----\n{key}-----END PGP PRIVATE KEY BLOCK-----\n");
    for (before, after) in [(0, 0), (19_000, 19_000), (39_000, 0), (100_000, 0), (100_000, 100_000)] {
        let kept = redact_clip(&format!(
            "{}{block}{}",
            line.repeat(before / 32),
            line.repeat(after / 32)
        ));
        assert!(!kept.contains("s3cret"), "{before} {after}");
    }
    // What fits is untouched.
    let small = line.repeat(100);
    assert_eq!(redact_clip(&small), small);
    let big = line.repeat(100_000);
    assert_eq!(redact_clip(&big), clip(&redact(&big)));
}

#[test]
fn quotes_and_dots_are_stripped_in_linear_time() {
    assert_eq!(strip_quotes("**\"When x, always y.\"**."), "When x, always y.");
    assert_eq!(strip_quotes("\"` a `\"!"), "a");
    assert_eq!(strip_quotes("\"run `__init__`\""), "run `__init__`");
    for text in [
        format!("{}{}", "\"".repeat(100_000), ".".repeat(100_000)),
        format!("{}{}", "*".repeat(100_000), "!".repeat(100_000)),
        "\".".repeat(100_000),
        format!("{}{}{}", "\"".repeat(60_000), ". ".repeat(60_000), "\".".repeat(60_000)),
    ] {
        let started = Instant::now();
        strip_quotes(&text);
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    }
}

#[test]
fn a_redacted_secret_is_not_a_keyword() {
    let det = detect_correction("no, that is wrong, the billing password=Zq9xK2mVb7 is in the vault").unwrap();
    assert!(
        !det.keywords
            .iter()
            .any(|k| k.contains("zq9x") || k.contains("redacted")),
        "{:?}",
        det.keywords
    );
    assert_eq!(
        tokenize("[redacted] and [redacted private key]", 8),
        Vec::<String>::new()
    );
}

#[test]
fn a_rule_that_holds_a_secret_is_refused_without_quoting_it() {
    for text in [
        format!("When calling the API, always pass password={PW} because it is required."),
        format!(
            "When calling the API, always use {} because the default is revoked.",
            join("ghp_", &"a1B2".repeat(8))
        ),
        "When calling the API, always send token [redacted] because it is required.".to_owned(),
        // Refused even when it is not a well formed rule, so that no format message quotes it.
        format!("password={PW}"),
    ] {
        let check = validate_rule(&text, &[], None);
        let errors = check.errors.join(" ");
        assert!(errors.contains("contains a secret"), "{text}: {errors}");
        assert!(check.parsed.is_none() && !errors.contains(PW) && !errors.contains("a1B2a1B2"));
    }
    for text in [
        "When calling the API, always read the token from `GITHUB_TOKEN` because hardcoded tokens leak.",
        "When running `curl`, always pass `-u $USER:$TOKEN` because the values differ per machine.",
        "When calling the LLM, always set max_tokens=4096 because longer replies are cut off.",
        "When editing workflows, always keep `id-token: write` because the deploy needs it.",
    ] {
        let check = validate_rule(text, &[], None);
        assert!(check.ok(), "{text}: {:?}", check.errors);
    }
}

fn read_all(dir: &Path, out: &mut String) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        out.push_str(&path.to_string_lossy());
        out.push('\n');
        if path.is_dir() {
            read_all(&path, out);
        } else if let Ok(bytes) = fs::read(&path) {
            out.push_str(&String::from_utf8_lossy(&bytes));
            out.push('\n');
        }
    }
}

/// Every byte Reflector wrote, lowercased so that a lowercased copy of a secret is found too.
fn everything_on_disk(env: &Env) -> String {
    let mut all = String::new();
    read_all(env.data.path(), &mut all);
    all.to_lowercase()
}

/// A session that keeps every answer of the hooks.
struct Recorded<'a> {
    s: Session<'a>,
    outputs: String,
}

impl Recorded<'_> {
    fn hook(&mut self, name: &str, extra: Value) {
        if let Some(out) = self.s.hook(name, extra) {
            self.outputs.push_str(&out.to_string());
        }
    }

    fn prompt(&mut self, prompt: &str) {
        self.hook("user-prompt", json!({ "prompt": prompt }));
    }

    fn failed_call(&mut self, tool: &str, input: Value, error: &str, id: &str) {
        self.hook(
            "pre-tool",
            json!({ "tool_name": tool, "tool_input": input, "tool_use_id": id }),
        );
        self.hook(
            "post-tool",
            json!({ "hook_event_name": "PostToolUseFailure", "tool_name": tool, "tool_input": input, "tool_use_id": id, "error": error }),
        );
    }

    fn stop(&mut self, message: &str) {
        self.hook(
            "stop",
            json!({ "last_assistant_message": message, "stop_hook_active": false }),
        );
        self.hook(
            "stop",
            json!({ "last_assistant_message": message, "stop_hook_active": true }),
        );
    }
}

#[test]
fn no_path_writes_or_repeats_a_secret() {
    let tail = "16C7e42F292c6912E7710c838347Ae178B4a";
    let gh = join("ghp_", tail);
    let aws = join("AKIA", "IOSFODNN7EXAMPLE");
    let pw = "Tr0ub4dorXyz9";
    let env = Env::new();
    let mut r = Recorded {
        s: env.session("s1"),
        outputs: String::new(),
    };

    // Correction prompts, a plain prompt and an apology.
    r.prompt(&format!("no, that's wrong, the token is {gh} not the other one"));
    r.prompt(&format!("no, that's wrong again, use {aws} instead of the old key"));
    r.prompt(&format!("no, never use password={pw} here, use the vault"));
    r.prompt(&format!("deploy with key {aws}"));
    r.stop("You're right, my mistake.");

    // A secret as a command's second word, and in other places of a command.
    for (i, command) in [
        format!("echo {gh} | gh auth login --with-token"),
        format!("npm token {gh}"),
        format!("vercel login {aws}"),
        format!("{gh} --help"),
        format!("curl -u admin:{pw} https://x.test"),
        format!("mysql -p{pw} app"),
    ]
    .iter()
    .enumerate()
    {
        for n in 0..3 {
            let id = format!("cmd-{i}-{n}");
            r.failed_call(
                "Bash",
                json!({ "command": command }),
                &format!("Exit code 1\nerror: rejected {command}"),
                &id,
            );
        }
    }

    // A failed request whose address carries the secret.
    for (i, url) in [
        format!("https://api.example.com/?access_token={gh}"),
        format!("https://api.example.com/?key={pw}"),
        format!("https://hooks.example.com/t/{gh}"),
    ]
    .iter()
    .enumerate()
    {
        for n in 0..3 {
            let id = format!("url-{i}-{n}");
            r.failed_call("WebFetch", json!({ "url": url }), "403 Forbidden", &id);
        }
    }
    r.failed_call(
        "Grep",
        json!({ "pattern": "x", "query": format!("token={pw}") }),
        "no such file",
        "grep",
    );

    // Rules that hold one: typed, revised, recorded, imported, and written by the agent.
    let rule = format!("When calling the GitHub API, always send token {gh} because anonymous calls are rate limited.");
    r.prompt(&format!("/reflector add {rule}"));
    r.prompt("/reflector add When testing, always run `npm ci` first because tests fail otherwise.");
    r.prompt(&format!("/reflector revise r1 {rule}"));
    r.prompt(&format!("/reflector validate {rule}"));
    r.prompt(&format!(
        "/reflector record recall \"forgot the key {aws}\" --key password={pw}"
    ));
    fs::write(
        env.repo.join("RULES.md"),
        format!("- {rule}\n- When connecting, always use password={pw} because it is required.\n"),
    )
    .unwrap();
    for memory in [vec![], vec!["--memory"]] {
        let mut args = vec!["import", "RULES.md", "--session", "s1"];
        args.extend(memory);
        let out = env.cli(&args);
        assert!(
            out.out.contains("2 refused because they contain a secret") || out.out.contains("into project memory"),
            "{}",
            out.out
        );
        r.outputs.push_str(&out.out);
    }
    for i in 0..3 {
        r.prompt(&format!("no, that's wrong, the GitHub API call failed again ({i})"));
    }
    let pending: Vec<String> = r.s.state().patterns.iter().map(|p| p.id.clone()).collect();
    for id in &pending {
        r.stop(&format!("Adding rule [{id}]: \"{rule}\""));
        r.stop(&format!("Adding rule [{id}]: \"password={pw} is the one to use\""));
    }
    r.stop(&format!("Adding rule: \"{rule}\""));
    r.stop(&format!("Revising rule [r1]: \"{rule}\""));
    r.hook(
        "subagent-stop",
        json!({ "last_assistant_message": format!("Adding rule [p1]: \"{rule}\"") }),
    );
    r.hook("session-start", json!({ "source": "compact" }));
    r.prompt("call the GitHub API");
    for command in [
        ["export"].as_slice(),
        &["list"],
        &["log"],
        &["report"],
        &["sync-md"],
        &["status"],
    ] {
        let mut args = command.to_vec();
        args.extend(["--session", "s1"]);
        r.outputs.push_str(&env.cli(&args).out);
    }

    assert!(!r.s.state().mistakes.is_empty() && !r.s.state().rules.is_empty());
    let disk = everything_on_disk(&env);
    let mut project = String::new();
    read_all(env.repo.path(), &mut project);
    // RULES.md is the user's own file; what Reflector wrote beside it is not.
    let written = project
        .replace(&rule, "")
        .replace(&format!("password={pw} because"), "");
    let outputs = r.outputs.to_lowercase();
    for secret in [tail, &aws[4..], pw] {
        // A piece of a secret is found too: some texts are cut short.
        let piece = secret[..10].to_lowercase();
        for (place, text) in [
            ("disk", &disk),
            ("outputs", &outputs),
            ("project", &written.to_lowercase()),
        ] {
            if let Some(at) = text.find(&piece) {
                let from = (0..=at.saturating_sub(120))
                    .rev()
                    .find(|&i| text.is_char_boundary(i))
                    .unwrap_or(0);
                panic!(
                    "{secret} in {place}: …{}",
                    text[from..].chars().take(200).collect::<String>()
                );
            }
        }
    }
}

#[test]
fn a_password_that_looks_a_little_like_code_is_still_redacted() {
    for password in [
        "abc(123)XYZ",
        "kJ[9x!2mQvT",
        "Zx<9aB!c2",
        "$uperSecret1",
        "env.Pr0d2024",
        "2024#Secret",
    ] {
        for text in [
            format!("DB_PASSWORD={password}"),
            format!("\"password\": \"{password}\""),
            format!("postgres://app:{password}@db/x"),
        ] {
            let out = redact(&text);
            assert!(!out.contains(password), "{text:?} -> {out:?}");
        }
    }
}

#[test]
fn passwords_handed_to_programs_are_redacted() {
    let text = |line: &str| line.replace("PW", PW);
    for line in [
        "curl -sku admin:PW https://x.test",
        "docker login -u ci -p PW registry.test",
        "redis-cli -h cache -a PW ping",
        "aws configure set aws_secret_access_key PW",
        "npm config set //r.test/:_authToken PW",
        "gh secret set DEPLOY --body PW",
        "SSHPASS=PW sshpass -e ssh host",
        "echo PW | sudo -S apt-get update",
        "echo PW | docker login -u me --password-stdin",
        "psql -c \"ALTER ROLE app WITH PASSWORD 'PW'\"",
        "curl -H \"Cookie: theme=dark; session=PW\" https://x.test",
        "curl 'https://b.test/k?X-Amz-Signature=PW'",
        "openssl rsa -passin pass:PW -in k",
        "zip -P PW a.zip f",
        "smbclient //h/s -U admin%PW",
        "MASTER_KEY=PW",
        "setx API_TOKEN PW",
        "the password is PW",
    ] {
        let line = text(line);
        let out = redact(&line);
        assert!(!out.contains(PW), "{line:?} -> {out:?}");
    }
}

#[test]
fn code_and_commands_that_only_name_secrets_stay_as_written() {
    for text in [
        "use `cargo test auth::tests`",
        "use crate::auth::Session;",
        "pytest t.py::TestAuth::test_ok",
        "npm run auth:check",
        "redis-cli GET token:user:1",
        "const token = await getToken()",
        "auth: AuthConfig",
        "--auth-mode=login",
        "find /var/lib/mysql -print",
        "find . -name mysql -print",
        "go test ./store/mysql -parallel=4",
        "curl -sf localhost && docker run -u root:root img",
        "mkpasswd: command not found",
        "bash: oauth2-proxy: command not found",
        "echo hello | sudo -S tee /etc/x",
    ] {
        assert_eq!(redact(text), text);
    }
    let rule = "When running the auth tests, always use `cargo test auth::tests` because plain filters match too much.";
    assert!(validate_rule(rule, &[], None).ok());
}

#[test]
fn many_addresses_in_one_word_take_linear_time() {
    let started = Instant::now();
    redact(&"a://h:$X/@".repeat(60_000));
    redact(&"a://h:***/@".repeat(60_000));
    assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
}

#[test]
fn a_name_ending_in_pass_holds_a_password() {
    for (text, secret) in [
        ("DB_PASS=HorseStaple", "HorseStaple"),
        ("export DB_PASS=SunShine && ./run.sh", "SunShine"),
        ("docker run -e MYSQL_PASS=BlueMonkey img", "BlueMonkey"),
        ("api_key: QwErTyUiOpAsDfGhJkLz", "QwErTyUiOp"),
        ("DB_PASSWORD=Passw0rd(1)", "Passw0rd"),
    ] {
        assert!(!redact(text).contains(secret), "{text:?} -> {:?}", redact(text));
    }
}

#[test]
fn ordinary_code_stays_as_written() {
    for text in [
        "const token = req.cookies?.token;",
        "const apiKey = process.env.API_KEY!;",
        "const token = jwt.sign({ id: user.id }, secretKey)",
        "$password = Hash::make($request->password);",
        "password_hash = hashlib.sha256(pw.encode()).hexdigest()",
        "token = str(uuid.uuid4())",
        "String token = authHeader.substring(7);",
        "const authorization = getOauth2Header(user);",
        "token = tokens[i+1]",
        "token = request.headers[\"Authorization\"].split()[1]",
        "auth: (ctx) => ctx.user",
        "SESSION_KEY = 'cart'",
        "session_key = f\"user:{user_id}\"",
        "grep -rn password 'src/' 'tests/'",
        "ValueError: password 'confirm_password' is a required field",
        "curl http://localhost:3000?email=test@example.test",
        "http://localhost:5173#/users/@me",
        "Set-Cookie: sid=abc; Max-Age=31536000; SameSite=Lax",
    ] {
        assert_eq!(redact(text), text);
    }
}

/// A string of `n` characters of `alphabet`. Built here so that no scanner takes this file for a leak.
fn made_of(alphabet: &str, n: usize) -> String {
    alphabet.chars().cycle().take(n).collect()
}

#[test]
fn keys_of_many_providers_are_redacted() {
    let any = "Zq7Xw2Lm9Rt4Vb8Nc3Ks6";
    let hex = "9f3a07bc21de";
    let upper = "Q7X2L9R4V8N3K6";
    for (prefix, alphabet, n) in [
        ("AKIA", upper, 16),
        ("ghp_", any, 36),
        ("glpat-", any, 20),
        ("sk_live_", any, 24),
        ("sk-proj-", any, 40),
        ("AIza", any, 35),
        ("npm_", any, 36),
        ("hf_", any, 34),
        ("SK", hex, 32),
        ("key-", hex, 32),
        ("dop_v1_", hex, 64),
        ("dapi", hex, 32),
        ("dp.pt.", any, 40),
        ("ntn_1", any, 46),
        ("sbp_", hex, 40),
        ("figd_", any, 40),
        ("PMAK-", any, 59),
        ("glc_eyJ", any, 40),
        ("patAbCdEfGh123456.", hex, 64),
        ("pplx-", any, 48),
        ("AGE-SECRET-KEY-1", upper, 58),
        ("re_AbCd1234_", any, 24),
        ("sq0atp-", any, 22),
        ("EAAG", any, 90),
    ] {
        let key = format!("{prefix}{}", made_of(alphabet, n));
        let said = redact(&format!("request failed for {key} today"));
        assert!(!said.contains(&key), "{prefix}: {said}");
    }
}

#[test]
fn a_secret_is_redacted_in_a_table_in_prose_and_in_a_pipe() {
    let secret = made_of("Zq7Xw2Lm9Rt4Vb8Nc3Ks6", 24);
    for text in [
        format!("| password | {secret} |"),
        format!("| API key | {secret} | prod |"),
        format!("API key: {secret}"),
        format!("The access token: {secret} expired"),
        format!("echo {secret} | gh auth login --with-token"),
    ] {
        assert!(!redact(&text).contains(&secret), "{text}");
    }
    for plain in [
        "| password | required |",
        "| token | string |",
        "API key: see the dashboard",
        "Access token: expired",
        "call re_compile_pattern_for_every_line_of_input_now",
        "patientRepository.findByLastNameAndFirstNameOrderByBirthDateDesc",
        "API key: process.env.GA4_API_KEY",
        "Secret key: ~/.aws/s3/credentials",
        "| api key | `GA4_API_KEY` |",
        "glsa_check_all_affected_packages_in_repository",
        "glc_context_capture_default_framebuffer_to_stream",
        "re_absolute_urlpatternwithnamedgroups",
        "data: AAAA/EAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ] {
        assert_eq!(redact(plain), plain);
    }
}
