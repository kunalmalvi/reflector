# Security Policy

## Supported versions

Only the latest release receives security fixes.

## Reporting a vulnerability

Please **do not open a public issue** for security problems.

Use GitHub's private reporting instead: open the [Security tab](https://github.com/kunalmalvi/reflector/security/advisories/new) and choose **Report a vulnerability**. If that button is not there, contact the maintainer, [@kunalmalvi](https://github.com/kunalmalvi), privately through the contact details on the profile.

Include the version, your harness and operating system, steps to reproduce, and what an attacker could do. Remove any real secrets from logs before sending them.

We will answer as soon as we can.

## What Reflector does with your data

- It runs on your machine and makes no network connections.
- It stores short snippets of errors and messages in your state folder, after redacting common kinds of secrets, in files that only you can read (Linux and macOS).
- Redaction is a safety net, not a guarantee. Delete the state folder if in doubt.

## What redaction misses

Redaction recognises a secret by its shape (the prefix of a provider's key, a private key block, a JWT) or by its name (`password=`, `--token`, an `Authorization` header). These are stored as written:

- A random string with no known prefix and nothing naming it, such as one pasted into a message or piped with `echo … | tool`.
- An encoded secret, for example in base64.
- A secret split over two lines.
- A password made only of letters, written in a sentence.
- A format nobody has added yet.

The state folder is not encrypted. `sync-md` copies rule text into `CLAUDE.md` or `AGENTS.md`, which you may commit.
