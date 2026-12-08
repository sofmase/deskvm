module deskvm/net

go 1.27

replace github.com/containers/gvisor-tap-vsock => ./third_party/gvisor-tap-vsock

// NetBird's own replacements (replace directives of dependencies do not apply here).
replace github.com/cloudflare/circl => codeberg.org/cunicu/circl v0.0.0-20230801113412-fec58fc7b5f6

replace github.com/mailru/easyjson => github.com/netbirdio/easyjson v0.9.0

replace golang.org/x/crypto => golang.org/x/crypto v0.59.0
