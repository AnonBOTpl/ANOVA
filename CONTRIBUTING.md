# Contributing to ANOVA

Thanks for your interest in ANOVA! This is a personal project, so please
keep contributions small and focused. There is no support SLA.

## Reporting bugs

Please use the issue templates. A good bug report includes:

- ANOVA version (shown in the title bar and in Settings)
- Windows version
- What you did, what you expected, and what happened instead
- Screenshots or the exact error message, if any

Please do not include private file paths, torrent names you would rather
keep private, or your IP address in public issues.

## Suggesting features

Open a feature request issue and describe the problem you want solved, not
only the solution you have in mind. ANOVA aims at a home user with a few
tasks, so features for hundreds of automated tasks may be out of scope.

## Pull requests

- Keep each pull request to one topic.
- Match the existing style (Rust: `cargo fmt` / clippy clean; frontend:
  TypeScript + Vue 3, existing component patterns).
- Add or update tests where practical (`app.bat test-core`, `test-web`,
  etc. — see the README for build prerequisites; note that a fresh clone
  does not build out of the box because the engine dependencies are not in
  this repository).
- User-visible strings go through `t()` with the Polish text as the key;
  add the English translation to `app/src/en.ts`.
- Update `CHANGELOG.md` under `## [Unreleased]` for user-visible changes.

## License

By contributing, you agree that your contributions are licensed under the
[MIT License](LICENSE).
