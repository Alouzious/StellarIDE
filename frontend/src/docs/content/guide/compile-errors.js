export default {
  title: 'Understanding compile errors',
  description: 'Common beginner errors and how to fix them in StellarIDE.',
  editFile: 'guide/compile-errors.js',
  sections: [
    {
      id: 'no-such-crate',
      title: '"no such crate" or dependency errors',
      body: `**Cause**: \`Cargo.toml\` is missing a dependency or the name is wrong.

**Fix**: Open \`Cargo.toml\` and confirm \`soroban-sdk = "30.1.0"\` (or your target version) is under \`[dependencies]\`.`,
    },
    {
      id: 'overflow-checks',
      title: '"overflow-checks is not enabled for profile release"',
      body: `**Cause**: The Stellar CLI refuses to build a contract unless integer overflow checks are turned on. Projects created before StellarIDE moved to Soroban SDK 30 do not have this setting.

**Fix**: Add this to the end of \`Cargo.toml\`:

\`\`\`toml
[profile.release]
opt-level = "z"
overflow-checks = true
debug = 0
strip = "symbols"
debug-assertions = false
panic = "abort"
codegen-units = 1
lto = true
\`\`\``,
    },
    {
      id: 'old-sdk-tests',
      title: 'Tests fail to compile inside soroban-env-host',
      body: `**Cause**: Projects still on \`soroban-sdk = "22.0.11"\` now pull in a newer \`ed25519-dalek\` that the old SDK does not compile against, so **Test** stops with \`the trait bound ChaCha20Rng: CryptoRng is not satisfied\`.

**Fix**: Change both \`soroban-sdk\` versions in \`Cargo.toml\` to \`30.1.0\`.`,
    },
    {
      id: 'address-type',
      title: '"cannot find type Address"',
      body: `**Cause**: \`Address\` is not imported from \`soroban_sdk\`.

**Fix**: Add \`Address\` to your import line:

\`\`\`rust
use soroban_sdk::{contract, contractimpl, Address, Env};
\`\`\``,
    },
    {
      id: 'function-not-found',
      title: '"function not found" or wrong method name',
      body: `**Cause**: Typo in a function name or calling a method that does not exist on the SDK type.

**Fix**: Check spelling and compare with [Soroban docs](https://developers.stellar.org/docs/build/smart-contracts). Use **Explain** in the IDE for context-specific help.`,
    },
    {
      id: 'require-auth',
      title: 'Missing require_auth() / audit warnings',
      body: `**Cause**: A function changes storage or moves value but does not verify who called it.

**Fix**: Add at the start of the function:

\`\`\`rust
caller.require_auth();
\`\`\`

Pass the \`Address\` of the account that must sign. Run **Audit** to confirm Scout no longer flags the issue.`,
    },
    {
      id: 'wasm-errors',
      title: 'WASM build errors',
      body: `**Cause**: Rust code uses features not allowed on-chain (std library, threads, etc.).

**Fix**: Keep \`#![no_std]\` at the top. Use \`soroban_sdk\` types only. Remove \`println!\` and standard library imports.`,
    },
  ],
}
