# Security

Report vulnerabilities privately to the maintainer through GitHub's **Report a vulnerability** option when available. If unavailable, request a private contact channel without describing the vulnerability in a public issue. Include the WolfB build and WebView2 runtime versions and a minimal reproduction using synthetic data.

## Local data and services

- Keep Windows and WebView2 updated. The profile is accessible to processes running as your Windows user.
- The vault uses PBKDF2, HKDF and AES-GCM for its encrypted payload. The local cache also stores connection settings, including a token and secret key. Treat the entire file as confidential. An unlocked vault exposes data to the running process.
- The DeepL API key is protected with Windows DPAPI for the current user. Invoking translation sends selected text to DeepL.
- Never upload real profiles, URLs containing credentials, performance logs, screenshots of private sites or vault data. Reproduce issues in an isolated test profile.
