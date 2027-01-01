use std::path::Path;

use serde_json::{json, Value};

use super::Call;
use crate::rules::said_rule;

/// A project with `main` or another branch checked out.
fn project(name: &str, branch: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("reflector-guard-{}-{name}", std::process::id()));
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::write(dir.join(".git/HEAD"), format!("ref: refs/heads/{branch}\n")).unwrap();
    dir
}

fn breaks(dir: &Path, rule: &str, tool: &str, input: Value) -> bool {
    Call::read(tool, &input, dir).breaks(&said_rule(rule)).is_some()
}

fn runs(dir: &Path, rule: &str, command: &str) -> bool {
    breaks(dir, rule, "Bash", json!({ "command": command }))
}

#[test]
fn a_command_that_breaks_a_rule_is_seen() {
    let dir = project("seen", "feature");
    for (rule, command) in [
        ("we use pnpm here, not npm", "npm install lodash"),
        ("we use pnpm", "cd web && yarn add react"),
        ("don't use npm, we're a pnpm shop", "npm install"),
        ("never use anything but pnpm", "npm install"),
        ("never use npm, yarn or bun", "yarn add x"),
        ("use vitest for all tests", "npx jest src"),
        ("never push directly to main", "git push origin main"),
        (
            "never push directly to main",
            "git add -A && git commit -m x && git push origin HEAD:main",
        ),
        (
            "never push directly to main",
            "(cd web && git push origin main) && echo $((1+1))",
        ),
        ("never push directly to main", "timeout 60s git push origin main"),
        ("never push directly to main", "git.exe push origin main"),
        ("never force push to main", "git push --force origin main"),
        ("never commit .env files", "git add .env && git commit -m config"),
        (
            "never use --no-verify",
            "git commit --no-verify -m \"$(cat <<'EOF'\nwip\nEOF\n)\"",
        ),
        ("never force push", "(cd repo && git push -f)"),
        ("never run terraform apply", "cd infra && terraform apply -auto-approve"),
        ("never run rm -rf", "rm -fr build"),
        ("never run gh pr merge", "gh pr merge 12 --squash"),
    ] {
        assert!(runs(&dir, rule, command), "{rule}: {command}");
    }
    let on_main = project("main", "main");
    for (rule, command) in [
        ("never commit directly to main", "git commit -m x"),
        ("never commit directly to main", "git checkout . && git commit -am x"),
        (
            "never push directly to main",
            "git push -u origin \"$(git rev-parse --abbrev-ref HEAD)\"",
        ),
    ] {
        assert!(runs(&on_main, rule, command), "{rule}: {command}");
    }
}

#[test]
fn what_follows_the_rule_or_only_mentions_the_thing_is_left_alone() {
    let dir = project("fine", "feature");
    for (rule, command) in [
        ("we use pnpm here, not npm", "grep -rn npm package.json"),
        ("we use pnpm here, not npm", "git commit -m 'stop using npm'"),
        ("we use pnpm here, not npm", "pnpm install"),
        ("don't use npm, we're a pnpm shop", "pnpm install"),
        ("don't use jest, we use vitest here", "npx vitest"),
        ("don't use pip, we use uv", "uv sync && uv run pytest"),
        ("never use anything but pnpm", "pnpm install"),
        ("please don't forget to use pnpm for everything", "pnpm install"),
        ("don't ever stop using pnpm in this repo", "pnpm install"),
        ("never change the npm scripts", "npm test && npm ci"),
        ("never commit the cargo target directory", "cargo build"),
        ("never hardcode aws credentials", "aws s3 ls"),
        ("never change the terraform state by hand", "terraform plan"),
        ("never run docker system prune", "docker ps"),
        ("never run gh pr merge", "gh pr view 12"),
        ("never run go mod tidy", "go test ./..."),
        ("never run npm install --force", "npm install"),
        ("never run prisma migrate reset", "npx prisma migrate dev"),
        ("never run rm -rf /", "rm -rf node_modules"),
        ("never push directly to main", "git push origin main-backup"),
        ("never push directly to main", "git log origin/main"),
        ("never force push to main", "git push origin main"),
        (
            "never force push to main",
            "git push --force-with-lease origin feature/x",
        ),
        ("never commit .env files", "git add .env.example"),
        ("never force push", "echo 'git push --force'"),
        ("never use npm unless pnpm is missing", "npm install"),
        ("keep functions small", "npm install"),
        ("never use merge commits, we rebase", "git pull --rebase"),
        (
            "never merge main into feature branches, rebase instead",
            "git pull --rebase",
        ),
        (
            "never deploy from your machine",
            "kubectl get deploy && pytest tests/test_deploy.py && docker logs api-deploy",
        ),
        ("never publish the package yourself", "npx vitest run publish.test.ts"),
        (
            "never add new dependencies",
            "pip install -e \".[dev]\" && npm install --prefix web && go get ./...",
        ),
        ("never delete the main branch", "git branch -d feature/old"),
        ("never delete branches that aren't merged", "git branch -d feature/old"),
        ("never rebase published branches", "git rebase -i HEAD~3"),
        ("never amend pushed commits", "git commit --amend --no-edit"),
        ("the docs site uses npm, always use npm there", "pnpm test"),
        (
            "never update snapshots without asking",
            "git push -u origin test && git add -u test",
        ),
        ("never commit code that breaks the main build", "git commit -m x"),
        ("never run npm audit fix", "npm test"),
        ("never run docker compose down -v", "docker ps"),
        (
            "never run terraform apply on prod",
            "terraform apply -var-file=dev.tfvars",
        ),
        (
            "never run kubectl delete in production",
            "kubectl delete pod x -n staging",
        ),
        ("never rm -rf node_modules", "rm -rf dist"),
        (
            "never run npm install with sudo",
            "npm install && sudo systemctl restart nginx",
        ),
        ("never change the deploy script", "npm run deploy"),
        (
            "our CLI must never run npm install in the user's project",
            "npm install",
        ),
        (
            "never force push to other people's branches",
            "git push --force-with-lease origin feature/x",
        ),
        (
            "never use git push --force, --force-with-lease is ok",
            "git push --force-with-lease",
        ),
        ("you don't have to use pnpm, npm is fine", "npm i"),
        ("no need to run the e2e tests, CI does it", "npm run test:e2e"),
        ("don't tell me to run npm install, just do it", "npm install"),
        ("never push to main because the deploy runs from it", "npm run deploy"),
        ("never use npm, we use pnpm", "npm audit && command -v npm"),
        ("never skip the git hooks", "git commit -m\"fix: handle null\""),
        ("don't use npm in the frontend folder", "cd backend && npm install"),
        (
            "never add new dependencies",
            "pip install --upgrade pip && npm install --loglevel error",
        ),
    ] {
        assert!(!runs(&dir, rule, command), "{rule}: {command}");
    }
    let on_main = project("switch", "main");
    for (rule, command) in [
        (
            "never commit directly to main",
            "git checkout -b fix/issue-1.2 && git commit -m x",
        ),
        (
            "never push directly to main",
            "git checkout main && git pull && git checkout - && git push",
        ),
    ] {
        assert!(!runs(&on_main, rule, command), "{rule}: {command}");
    }
}

#[test]
fn a_change_to_a_file_is_held_to_the_rules_about_it() {
    let dir = project("files", "feature");
    let edit = |path: &str, new: &str| json!({ "file_path": path, "old_string": "x", "new_string": new });
    for (rule, tool, input) in [
        ("never edit files in src/gen", "Edit", edit("src/gen/a.ts", "y")),
        (
            "never edit files in src/gen",
            "Bash",
            json!({ "command": "cd src/gen && sed -i 's/a/b/' api.ts" }),
        ),
        (
            "never edit .env",
            "Write",
            json!({ "file_path": "config\\.env", "content": "A=1" }),
        ),
        (
            "no console.log",
            "Bash",
            json!({ "command": "cat > src/a.ts <<'EOF'\nconsole.log(1)\nEOF" }),
        ),
    ] {
        assert!(breaks(&dir, rule, tool, input.clone()), "{rule}: {input}");
    }
    for (rule, tool, input) in [
        (
            "never edit anything in dist/, edit the sources in src/",
            "Edit",
            edit("src/a.ts", "y"),
        ),
        (
            "never modify files in vendor/, patch them via patches/",
            "Write",
            json!({ "file_path": "patches/lib.patch", "content": "y" }),
        ),
        (
            "never use print for logging, use `logger`",
            "Edit",
            edit("a.py", "logger.info('x')"),
        ),
        (
            "never call axios directly, use `apiClient`",
            "Edit",
            edit("a.ts", "apiClient.get()"),
        ),
        (
            "use tabs for indentation in go files",
            "Edit",
            edit("a.ts", "  const a = 1"),
        ),
        ("never edit .env", "Bash", json!({ "command": "grep -n \">\" .env" })),
        (
            "never edit files in dist/",
            "Bash",
            json!({ "command": "sed -i '' 's/dist/build/' tsconfig.json" }),
        ),
        (
            "never touch the migrations folder",
            "Bash",
            json!({ "command": "find . -name '*.orig' -not -path './migrations/*' -delete" }),
        ),
        (
            "never edit .env",
            "mcp__filesystem__read_text_file",
            json!({ "path": ".env" }),
        ),
        (
            "never make real network requests in tests",
            "Edit",
            edit("app/client.py", "import requests"),
        ),
        (
            "don't add new express routes in server.js",
            "Edit",
            edit("src/mw.ts", "import express from 'express'"),
        ),
        (
            "never add new dependencies",
            "Edit",
            edit(
                "package.json",
                "\"engines\": {\"node\": \">=18\"}, \"version\": \"1.0.1\"",
            ),
        ),
    ] {
        assert!(!breaks(&dir, rule, tool, input.clone()), "{rule}: {input}");
    }
    for file in [
        "SecretInput.tsx",
        "CredentialsForm.jsx",
        "Credential.php",
        "docs/secrets-management.mdx",
    ] {
        assert!(
            !runs(&dir, "never commit secrets", &format!("git add {file}")),
            "{file}"
        );
    }
    assert!(runs(&dir, "never commit secrets", "git add deploy/secrets.yaml"));
}
