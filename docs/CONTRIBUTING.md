# Contributing

Set up the full local stack with the [README](../README.md#install). You never need access to the project's hosted backend.

## Before you open a pull request

```bash
pnpm lint
pnpm typecheck
pnpm test
cargo test -p nugget
```

- Use conventional commits (`feat:`, `fix:`, `chore:`, `docs:`), with one logical change per commit.
- Prompts live in the Rust module that owns each surface. Explain prompt changes in the commit message.
- If you change the repo layout, commands, or conventions, update `CLAUDE.md` in the same pull request. It is also the most detailed map of the codebase.
- Record significant design choices in [DECISIONS.md](DECISIONS.md).

## Never commit real call data

Do not commit transcripts, recordings, or quotes from real calls, including in tests, docs, and screenshots. Do not commit names, email addresses, or install ids of real users. Write invented examples instead.

By contributing, you agree that your contribution is licensed under the [Apache License 2.0](../LICENSE).
