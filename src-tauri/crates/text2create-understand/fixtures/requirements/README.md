# Requirement Extraction Examples

Committed example requests for requirement extraction (#20). Each file has:

- `description`: what a user might write.
- `expect`: what any acceptable answer must satisfy: whether the project is supported, its domains, and the least number of requirements and open questions.
- `answer`: an example answer in the form of the schema, written by hand for the automated tests. It is not a recorded model response.

The automated tests check that each `answer` is accepted, matches `expect`, and becomes valid Project IR records. The manual evaluation against a real provider (see `docs/DEVELOPMENT.md`) sends each `description` and checks the model's answer against `expect` only.
