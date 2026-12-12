"""Optional source adapters and compatibility for dev.33 operator policies.

The workspace and runner never interpret a vendor name. This is the only
module in the reader that understands the original 'kind' shortcuts.
"""
import re
import subprocess

from deskvm_access import check, decode, ident, private_file, provider_files, resolve, valid_record


def installed_sources(lookup=resolve):
    """Only the service operator registers code. Policy files contain references."""
    def vault(provider):
        def read(root, record):
            check(valid_record(record) if provider == "keeper" else ident(record))
            return lookup(root, {"provider": provider, "record": record})
        return read
    return {key: vault(key) for key in ("bitwarden", "keeper")}


def check_source(root, name, record):
    """Preflight built-ins without a vault request."""
    if name == "_cluster":
        private_file(root / "aws", executable=True)
        private_file(root / (record["cluster"] + ".ca.pem"))
    else:
        if name != "keeper":
            check(ident(record))
        provider_files(root, name)


def compatibility_sources(lookup):
    return {"_cluster": cluster_token,
            "fixture": lambda root, ref: lookup(root, {"provider": "fixture", "record": ref})}


def cluster_token(root, record):
    raw = subprocess.run([str(private_file(root / "aws", executable=True)),
                          "eks", "get-token", "--profile", record["profile"],
                          "--cluster-name", record["cluster"], "--output", "json"],
                         capture_output=True, check=True, timeout=10, stdin=subprocess.DEVNULL,
                         env={"HOME": str(root), "AWS_PAGER": "", "AWS_CLI_AUTO_PROMPT": "off"}).stdout
    token = decode(raw)["status"]["token"]
    check(re.fullmatch(r"k8s-aws-v1\.[A-Za-z0-9_-]{1,8192}", token))
    return token


def legacy(p):
    """Translate the exact previous grammar. Internal adapters are never v2 sources."""
    keys = {"actors", "expires_at", "provider", "kind", "target"}
    kind = p["kind"]
    check(kind in {"gitlab", "jfrog", "bearer", "datadog", "eks", "fixture"})
    output = "sha256" if kind in ("gitlab", "jfrog", "fixture") else "field"
    keys.add(output)
    new = dict(actors=p["actors"], expires_at=p["expires_at"], target=p["target"],
               output={output: p[output]}, headers=[])

    def bind(name, source, record, style="raw"):
        new["headers"].append(dict(name=name, source=source, record=record, style=style))

    if kind == "eks":
        keys.update(["cluster", "profile"])
        check(p["provider"] == "aws" and ident(p["profile"]) and ident(p["cluster"]))
        bind("Authorization", "_cluster", dict(cluster=p["cluster"], profile=p["profile"]), "bearer")
        new["ca"] = p["cluster"]
    else:
        keys.add("record")
        source = p["provider"]
        check(source in (("fixture",) if kind == "fixture" else ("bitwarden", "keeper")))
        check(valid_record(p["record"]) if source == "keeper" else ident(p["record"]))
        if kind == "fixture":
            check(p["target"] == "fixture://sample")
        if kind == "gitlab":
            bind("PRIVATE-TOKEN", source, p["record"])
        elif kind == "datadog":
            keys.add("application_record")
            check(p["application_record"] != p["record"])
            check(valid_record(p["application_record"]) if source == "keeper" else ident(p["application_record"]))
            bind("DD-API-KEY", source, p["record"])
            bind("DD-APPLICATION-KEY", source, p["application_record"])
        else:
            bind("Authorization", source, p["record"], "bearer")
    check(set(p) == keys)
    return new
