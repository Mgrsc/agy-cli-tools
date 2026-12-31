#!/usr/bin/env python3
import json
import mimetypes
import os
import pathlib
import sys
import urllib.error
import urllib.parse
import urllib.request
import uuid


def is_github_host(server_url):
    host = urllib.parse.urlparse(server_url).netloc.lower()
    return host in ("github.com", "api.github.com")


def api_request(base_url, token, method, path, data=None, content_type=None, github=False):
    url = path if path.startswith("https://") or path.startswith("http://") else f"{base_url.rstrip('/')}{path}"
    headers = {
        "Authorization": f"Bearer {token}" if github else f"token {token}",
        "Accept": "application/vnd.github+json" if github else "application/json",
        "User-Agent": "agy-cli-tools-ci/1.0",
    }
    if content_type:
        headers["Content-Type"] = content_type
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=120) as resp:
            raw = resp.read()
            return resp.status, json.loads(raw.decode("utf-8")) if raw else None
    except urllib.error.HTTPError as err:
        body = err.read().decode("utf-8", errors="replace")
        return err.code, body


def upload_asset(base_url, token, path, file_path, github=False):
    ctype = mimetypes.guess_type(file_path.name)[0] or "application/octet-stream"
    file_bytes = file_path.read_bytes()
    if github:
        return api_request(
            base_url,
            token,
            "POST",
            path,
            data=file_bytes,
            content_type=ctype,
            github=True,
        )
    boundary = f"----agy-cli-tools-{uuid.uuid4().hex}"
    head = (
        f"--{boundary}\r\n"
        f'Content-Disposition: form-data; name="attachment"; filename="{file_path.name}"\r\n'
        f"Content-Type: {ctype}\r\n\r\n"
    ).encode("utf-8")
    tail = f"\r\n--{boundary}--\r\n".encode("utf-8")
    return api_request(
        base_url,
        token,
        "POST",
        path,
        data=head + file_bytes + tail,
        content_type=f"multipart/form-data; boundary={boundary}",
        github=False,
    )


def resolve_cargo_version():
    cargo_toml = pathlib.Path(__file__).resolve().parent.parent / "crates" / "agy-tools" / "Cargo.toml"
    for line in cargo_toml.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line.startswith('version = "') and line.endswith('"'):
            return line[len('version = "'):-1]
    return "0.1.0"


def main():
    if len(sys.argv) < 2:
        raise SystemExit("Usage: publish-release.py <dist_dir>")

    dist_dir = pathlib.Path(sys.argv[1])
    if not dist_dir.is_dir():
        raise SystemExit(f"Missing dist directory: {dist_dir}")

    server = os.environ.get("GITHUB_SERVER_URL", "https://github.com")
    api_url = os.environ.get("GITHUB_API_URL", "").strip()
    repo = os.environ["GITHUB_REPOSITORY"]
    token = os.environ["GITHUB_TOKEN"]
    ref = os.environ.get("GITHUB_REF", "")
    ref_name = os.environ.get("GITHUB_REF_NAME", "main")
    sha = os.environ.get("GITHUB_SHA", "")
    override_tag = os.environ.get("RELEASE_TAG", "").strip()

    github = is_github_host(server) or (api_url and is_github_host(api_url))
    base_url = (api_url or "https://api.github.com") if github else server
    repo_api = f"/repos/{repo}" if github else f"/api/v1/repos/{repo}"

    is_tag = ref.startswith("refs/tags/")
    if override_tag:
        tag = override_tag
        prerelease = "-" in tag
    elif is_tag:
        tag = ref_name
        prerelease = "-" in tag
    else:
        tag = f"v{resolve_cargo_version()}"
        prerelease = "-" in tag

    title = f"agy-cli-tools {tag}"
    body = (
        f"Automated build for `{tag}` (commit `{sha[:10]}`)."
        if sha
        else f"Automated build for `{tag}`."
    )

    encoded_tag = urllib.parse.quote(tag, safe="")
    status, existing = api_request(
        base_url, token, "GET", f"{repo_api}/releases/tags/{encoded_tag}", github=github
    )

    release_body = {
        "tag_name": tag,
        "target_commitish": sha or ref_name,
        "name": title,
        "body": body,
        "draft": False,
        "prerelease": prerelease,
    }
    if github:
        release_body["make_latest"] = "false" if prerelease else "true"
    payload = json.dumps(release_body).encode("utf-8")

    if status == 200 and isinstance(existing, dict):
        rel_id = existing["id"]
        status, updated = api_request(
            base_url,
            token,
            "PATCH",
            f"{repo_api}/releases/{rel_id}",
            payload,
            "application/json",
            github=github,
        )
        if status not in (200, 201):
            raise SystemExit(f"Failed to update release {tag}: HTTP {status} {updated}")
        status, assets = api_request(
            base_url, token, "GET", f"{repo_api}/releases/{rel_id}/assets", github=github
        )
        if status != 200 or not isinstance(assets, list):
            raise SystemExit(f"Failed to list release assets for {tag}: HTTP {status} {assets}")
        for asset in assets:
            del_status, del_resp = api_request(
                base_url,
                token,
                "DELETE",
                f"{repo_api}/releases/assets/{asset['id']}"
                if github
                else f"{repo_api}/releases/{rel_id}/assets/{asset['id']}",
                github=github,
            )
            if del_status not in (200, 204):
                raise SystemExit(
                    f"Failed to delete asset {asset['id']}: HTTP {del_status} {del_resp}"
                )
    elif status == 404:
        status, created = api_request(
            base_url,
            token,
            "POST",
            f"{repo_api}/releases",
            payload,
            "application/json",
            github=github,
        )
        if status not in (200, 201) or not isinstance(created, dict):
            raise SystemExit(f"Failed to create release {tag}: HTTP {status} {created}")
        rel_id = created["id"]
    else:
        raise SystemExit(f"Unexpected HTTP {status} checking release {tag}: {existing}")

    files = sorted(
        (p for p in dist_dir.iterdir() if p.is_file() and not p.is_symlink()),
        key=lambda p: (p.name == "SHA256SUMS.txt", p.name),
    )
    if not files:
        raise SystemExit(f"No artifacts found in {dist_dir}")

    for path in files:
        name = urllib.parse.quote(path.name, safe="")
        upload_path = (
            f"https://uploads.github.com/repos/{repo}/releases/{rel_id}/assets?name={name}"
            if github
            else f"{repo_api}/releases/{rel_id}/assets?name={name}"
        )
        status, resp = upload_asset(base_url, token, upload_path, path, github=github)
        if status not in (200, 201):
            raise SystemExit(f"Failed to upload {path.name}: HTTP {status} {resp}")
        print(f"Uploaded {path.name} ({path.stat().st_size} bytes)")

    print(f"Published release: {server.rstrip('/')}/{repo}/releases/tag/{tag}")


if __name__ == "__main__":
    main()
