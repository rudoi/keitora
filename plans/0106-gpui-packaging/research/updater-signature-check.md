# Do cargo-packager's updater signatures verify under tauri-plugin-updater?

**Verdict: yes, without a signed version.** (2026-11-29, a throwaway key and payload in a scratch
folder; nothing kept.)

1. `cargo packager signer generate --path k.key --password … --ci` (cargo-packager 0.11.8).
2. `cargo packager signer sign -k k.key payload.bin` → `payload.bin.sig`.
3. A scratch verifier doing exactly what `tauri-plugin-updater` 2.14.1's `verify_signature` does:
   base64-decode the public key and the `.sig`, `PublicKey::decode` / `Signature::decode`
   (`minisign-verify` 0.3), `verify(data, &sig, true)`, then read `version:` from the trusted
   comment.

Result:

```
verify: ok
trusted comment: timestamp:<secs>	file:payload.bin
signed version: None
tampered: rejected
```

So the key format, the `.sig` encoding and the signature are compatible with the Tauri updater.
The trusted comment carries no `version:`, which tauri-plugin-updater accepts unless the app opts
into `require_signed_version`; the Tauri app doesn't opt in today (no `require_signed_version` in
`src-tauri/src`). Binding the version is #111's decision.
