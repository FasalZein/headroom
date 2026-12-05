# OS keychain for tokens, not Deadbolt

Headroom keeps the tokens of accounts you add in the OS keychain through `rune::credentials`: macOS Keychain, Windows Credential Manager, or Linux Secret Service. Deadbolt was the obvious choice in this ecosystem, but it can't be used as a library: it runs as a separate background service reached over a socket, its crates are not published, and it has no Windows support.
