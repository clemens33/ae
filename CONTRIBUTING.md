# Contributing

1. For a bug, run `ae doctor` and open a [bug report](https://github.com/clemens33/ae/issues/new/choose).
2. For a change, open an issue first and describe the problem. Please wait for an answer before you write much code.
3. Keep a change small: one problem, one pull request.
4. Read [AGENTS.md](AGENTS.md). Its rules count for people and for agents.
5. Set up the tools once with `just rust-setup` ([development guide](docs/development.md)).
6. Add a test that fails without your change.
7. Commit your work, then run `just test-affected`. It must be green.
8. Do not put names, paths, keys or messages from your machine into code, tests or recordings.
9. One person reviews everything. An answer can take a while, and some changes get a no.
10. Your contribution is under the [MIT licence](LICENSE), like the rest of ae.
