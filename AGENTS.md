# Voxel engine development

The desktop client runs the voxel engine locally. `server/` is a very early, independent prototype. Client, engine, input, and shader work can be developed and validated without running the server. Keep server changes and server-specific checks scoped to tasks that explicitly involve the prototype.

## Repository layout

- `client/` is the desktop application. It handles windowing, the event loop, GPU rendering, and configuration and shader hot reload.
- `shared/` contains the local `voxine` engine crate, including chunks, world generation, meshing, and physics.
- `input/` handles keyboard, mouse, and gamepad input.
- `shader/` contains the WGSL shader sources.

## Development and validation

Run `cargo run -p client` from the repository root so the client can find `config.toml`, `keymap.json`, and `shader/`.

- `cargo check -p client -p input -p voxine` checks the desktop app and its local crates.
- `cargo test -p client -p input -p voxine` runs their tests.
- `cargo fmt --check -p client -p input -p voxine` checks Rust formatting for those crates.

Cargo may still resolve the prototype's Git dependency because the server is a workspace member.

Keep changes within the existing module boundaries and follow rustfmt conventions. Match verification to the change.
Screenshots and screen recordings of the running client are unavailable.

## Tests

Add tests only when they provide a useful signal, such as catching a plausible regression or verifying behavior that existing tests miss.

