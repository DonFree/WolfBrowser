# Security

Report vulnerabilities privately to the maintainer through GitHub's **Report a vulnerability** option when available. If unavailable, request a private contact channel without describing the vulnerability in a public issue. Include the WolfB build and WebView2 runtime versions and a minimal reproduction using synthetic data.

## Local data and services

- Keep Windows and WebView2 updated. The profile is accessible to processes running as your Windows user.
- The vault uses PBKDF2, HKDF and AES-GCM for its encrypted payload. WolfB wraps the entire local cache, including its sync token and secret key, in current-user Windows DPAPI. Processes running as that user can also call DPAPI. The master password still protects the vault payload.
- Vault setup and all network operations require HTTPS. Existing HTTP configurations can still unlock a cached vault locally. Obtain an HTTPS setup code to resume syncing. WolfB wipes sensitive buffers it owns on drop. Windows, WebView2 and libraries may retain separate copies.
- On startup WolfB seals a legacy `pwvault.json`, reads the temporary file back, and verifies the original bytes before replacing it. If protection fails, the original may still contain unprotected connection settings. Close other windows and retry. Keep any older backup copies confidential.
- Older builds cannot read the new file. Keep your setup code and master password separately for recovery on another PC or Windows account. If the cache cannot be opened, preserve the file and retry under the original account. WolfB will not replace an unreadable cache.
- The DeepL API key is protected with Windows DPAPI for the current user. Invoking translation sends selected text to DeepL.
- Never upload real profiles, URLs containing credentials, performance logs, screenshots of private sites or vault data. Reproduce issues in an isolated test profile.
