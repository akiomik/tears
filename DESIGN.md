# Design

Decisions about this repository that later changes are judged by. What the crate
promises is in the [RFCs](docs/rfcs/README.md), not here. A pull request that makes
such a decision, or changes one, updates this file.

## Checks

- **Checks that guard what reaches a user come first.** They are kept, and a gap in
  them is worth closing.
- **What only looks after the repository itself is kept small.** A number counted by
  hand, or code that nothing uses, is removed rather than given a check of its own.
