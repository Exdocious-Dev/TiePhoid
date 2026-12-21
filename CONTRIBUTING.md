# Contributing to Tiephoid

Thank you for helping.

- **Problems:** [GitHub Issues](https://github.com/Exdocious-Dev/TiePhoid/issues) (public, needs an account) or
  https://tiephoid.com/report/ (private, no account), whichever suits you. Security problems go
  [in private](SECURITY.md).
- **Ideas:** GitHub Issues too, or the board at https://tiephoid.com/ideas/
- **Code:** for anything bigger than a small fix, please open an issue first.

## Licence

Contributions are accepted under the **GNU GPL v3 or later**, the same licence as Tiephoid ([LICENSE](LICENSE),
[NOTICE.md](NOTICE.md)). By sending one you confirm that you wrote it, or have the right to give it under that
licence. You keep the copyright to your work.

## Code

- **No third-party packages.** Every format, effect and tool is written for Tiephoid from published specifications.
- **Outside material** (pictures, sounds, data) only if it is CC0. Never add private recordings or speech models.
- **Same on Windows and Linux.** Operating system features only as an optional fast path with our own code behind it.
- **Before a pull request:** `cargo build --release` without warnings, and `cargo test --release` passing.
  Add a test for what you changed and one line to [CHANGELOG.md](CHANGELOG.md).

## Version numbers

**major.feature.fix**, one step at a time: the first number for a major change, the second for new features and content,
the third for fixes to a version that is already out. The maintainer picks the level.

Every pull request is reviewed by the maintainer before it goes in.
