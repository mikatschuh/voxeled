# Repository Guidelines

## Project Structure & Module Organization
- `server` contains the server
- `client` contains input, gpu and OS related stuff for a client
  - `src/main.rs` wires the winit event loop, camera, GPU drawer, and server.
  - Rendering lives under `src/gpu/` (camera controllers, shaders, textures like `*.png`, mesh/buffer helpers).
  - Input is in `src/input/`.
  - A sweep algorithm for physics is implemented in `collision.rs`. 
- `shared` includes all code that has to run on both
  - World logic and alot of utilities (the engine)
  - Voxel types and world generation
  - Core library entrypoint: `src/lib.rs`
  - Engine and runtime modules: `src/engine.rs`, `src/task*.rs`, `src/worker.rs`, `src/mpsc.rs`
  - Domain modules: `src/chunk/`, `src/world_gen/`, `src/physics/`, `src/netcode/`
  - Experimental/legacy code: `src/deprecated/`

## Build, Test, and Development Commands
- `cargo run` — launch the client with the default window and renderer.
- `cargo build --release` — optimized build for profiling/distribution.
- `cargo test` — run unit and integration tests.
- `cargo fmt` — format Rust sources; run before commits.
- `cargo clippy --all-targets --all-features` — lint for safety and idioms; treat warnings as actionable.
- `RUST_LOG=info cargo run` — enable structured logging via `env_logger`.

## Coding Style & Naming Conventions
- Follow rustfmt defaults (4-space indent, trailing commas, ordered `use` blocks).
- Modules/files use `snake_case`; types use `UpperCamelCase`; functions/locals use `snake_case`.
- Prefer small, focused modules under existing domains (`gpu`, `input`) rather than new top-level trees.
- Keep GPU resources (textures/shaders) close to their consumers in `src/gpu/`.

## Testing Guidelines
- For rendering or threading changes, add deterministic tests where possible and document any non-determinism.

## Commit & Pull Request Guidelines
- Use concise, imperative commit messages (e.g., `fix movement jitter`).
- PRs should describe behavior changes, performance impact, and test coverage.
- Include run commands and expected outputs (`cargo test`, `cargo clippy`).
- Provide screenshots or short clips for rendering changes; note seeds/settings used.

## Security & Configuration Tips
- Avoid embedding secrets; add configuration via environment variables.
- Prefer `Result` returns over panics in new I/O or threading paths.
- Keep dependencies current and favor pinned versions unless explicitly wildcarded.
