#!/usr/bin/env python3
"""Virus scan of a release's Windows installers, for .github/workflows/release-check.yml.

Sends each installer to VirusTotal (https://docs.virustotal.com/reference/overview) and reads back
what every antivirus engine says about it. The job fails when Microsoft's engine flags a file, or
gives no verdict: a flagged installer is quarantined on download by Microsoft Defender, so it must
not be promoted to latest. Other engines' detections are listed as warnings.

A file VirusTotal already knows (same SHA-256) is analysed again, not uploaded again. Without
$VIRUSTOTAL_API_KEY (the workflow never gives it to a pull request) nothing is sent and the step
passes with a warning.

VirusTotal runs each vendor's file scanner. Microsoft Defender on a PC also asks Microsoft's cloud,
which can flag a file this scan passed, so a clean result lowers the risk and does not remove it.
See docs/testing/release-check.md.
"""

import argparse
import hashlib
import json
import os
import sys
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path

API = "https://www.virustotal.com/api/v3"
GATE_ENGINE = "Microsoft"
FLAGGED = {"malicious", "suspicious"}
CLEAN = {"undetected", "harmless"}
# Larger files need a one-off upload address from the API.
DIRECT_UPLOAD_LIMIT = 32 * 1024 * 1024
POLL_SECONDS = 30
POLL_LIMIT_SECONDS = 20 * 60
# The free API allows four requests a minute.
RATE_LIMIT_WAIT_SECONDS = 60
SUBMISSION_URL = "https://www.microsoft.com/en-us/wdsi/filesubmission"


class ScanError(Exception):
    pass


def sha256_of(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def multipart(name, data):
    """A multipart/form-data body with one field, `file`."""
    boundary = uuid.uuid4().hex
    safe_name = name.replace('"', "")
    head = (
        f"--{boundary}\r\n"
        f'Content-Disposition: form-data; name="file"; filename="{safe_name}"\r\n'
        "Content-Type: application/octet-stream\r\n\r\n"
    ).encode()
    return head + data + f"\r\n--{boundary}--\r\n".encode(), f"multipart/form-data; boundary={boundary}"


class VirusTotal:
    """The four API calls the scan needs. Returns None for a file VirusTotal doesn't know."""

    def __init__(self, key, sleep=time.sleep, opener=urllib.request.urlopen):
        self.key = key
        self.sleep = sleep
        self.opener = opener

    def request(self, method, url, body=None, content_type=None):
        for attempt in range(5):
            req = urllib.request.Request(url, data=body, method=method)
            req.add_header("x-apikey", self.key)
            req.add_header("accept", "application/json")
            if content_type:
                req.add_header("content-type", content_type)
            try:
                with self.opener(req, timeout=300) as response:
                    return json.load(response)
            except urllib.error.HTTPError as error:
                error.close()
                if error.code == 404:
                    return None
                if error.code == 429 and attempt < 4:
                    self.sleep(RATE_LIMIT_WAIT_SECONDS)
                    continue
                # The key is only in a request header, never in the URL or this message.
                raise ScanError(f"VirusTotal answered HTTP {error.code} to {method} {url.split('?')[0]}") from None
            except urllib.error.URLError as error:
                if attempt < 4:
                    self.sleep(RATE_LIMIT_WAIT_SECONDS)
                    continue
                raise ScanError(f"VirusTotal could not be reached: {error.reason}") from None
        raise ScanError("VirusTotal kept answering 'too many requests'")

    def known(self, sha256):
        return self.request("GET", f"{API}/files/{sha256}") is not None

    def reanalyse(self, sha256):
        return self.request("POST", f"{API}/files/{sha256}/analyse")["data"]["id"]

    def upload(self, path):
        data = Path(path).read_bytes()
        url = f"{API}/files"
        if len(data) > DIRECT_UPLOAD_LIMIT:
            url = self.request("GET", f"{API}/files/upload_url")["data"]
        body, content_type = multipart(Path(path).name, data)
        return self.request("POST", url, body, content_type)["data"]["id"]

    def analysis(self, analysis_id):
        answer = self.request("GET", f"{API}/analyses/{analysis_id}")
        if answer is None:
            raise ScanError(f"VirusTotal has no analysis {analysis_id}")
        return answer["data"]["attributes"]


def judge(results):
    """What the engines' answers mean for the gate.

    Returns (status, gate_label, others): status is "clean", "flagged" or "no-verdict" for the
    gate engine; gate_label is its detection name or category; others lists (engine, detection
    name) for every other engine that flagged the file.
    """
    gate = results.get(GATE_ENGINE) or {}
    category = gate.get("category")
    if category in FLAGGED:
        status, label = "flagged", gate.get("result") or category
    elif category in CLEAN:
        status, label = "clean", category
    else:
        status, label = "no-verdict", category or "no answer"
    others = sorted(
        (engine, entry.get("result") or entry.get("category"))
        for engine, entry in results.items()
        if engine != GATE_ENGINE and (entry or {}).get("category") in FLAGGED
    )
    return status, label, others


def scan_file(client, path, clock=time.monotonic):
    """Upload or re-analyse one file and wait for the engines. Returns a dict for the report."""
    sha256 = sha256_of(path)
    analysis_id = client.reanalyse(sha256) if client.known(sha256) else client.upload(path)
    deadline = clock() + POLL_LIMIT_SECONDS
    while True:
        attributes = client.analysis(analysis_id)
        if attributes.get("status") == "completed":
            break
        if clock() >= deadline:
            raise ScanError(f"VirusTotal did not finish analysing {Path(path).name} in {POLL_LIMIT_SECONDS // 60} minutes")
        client.sleep(POLL_SECONDS)
    status, label, others = judge(attributes.get("results") or {})
    return {"name": Path(path).name, "sha256": sha256, "status": status, "label": label, "others": others}


def submission_text(report, tag, repo):
    """What to paste into Microsoft's false-positive form for a flagged file."""
    return "\n".join(
        [
            f"File: {report['name']}",
            f"SHA-256: {report['sha256']}",
            f"Detected as: {report['label']}",
            f"Download: https://github.com/{repo}/releases/tag/{tag}",
            "",
            "This is the Windows installer of Tillhouse, an open-source (MIT) accounting app.",
            f"It was built from the public source at https://github.com/{repo} (tag {tag}) by the",
            "repository's GitHub Actions release workflow, and is not code-signed. We believe the",
            "detection is a false positive and ask for the file to be reviewed.",
        ]
    )


def render(reports, tag, repo):
    """The job summary (Markdown) and the list of failures."""
    lines = ["### Virus scan (Windows installers)", ""]
    lines += ["| File | Microsoft | Other engines | Report |", "| --- | --- | --- | --- |"]
    failures = []
    for report in reports:
        mark = {"clean": "✅ clean", "flagged": f"❌ {report['label']}", "no-verdict": f"❌ no verdict ({report['label']})"}[report["status"]]
        others = ", ".join(f"{engine}: {name}" for engine, name in report["others"]) or "none"
        link = f"[VirusTotal](https://www.virustotal.com/gui/file/{report['sha256']})"
        lines.append(f"| `{report['name']}` | {mark} | {others} | {link} |")
        if report["status"] == "flagged":
            failures.append(f"{report['name']}: Microsoft flags it as {report['label']}")
        elif report["status"] == "no-verdict":
            failures.append(f"{report['name']}: Microsoft's engine gave no verdict ({report['label']}); run the job again")
    for report in reports:
        if report["status"] != "flagged":
            continue
        lines += [
            "",
            f"**{report['name']} is flagged.** Don't promote this release. Check the SHA-256 is the",
            f"build's own, then report a false positive at {SUBMISSION_URL} (as a software developer)",
            "with this text:",
            "",
            "```text",
            submission_text(report, tag, repo),
            "```",
        ]
    return "\n".join(lines) + "\n", failures


def write_summary(text):
    target = os.environ.get("GITHUB_STEP_SUMMARY")
    if target:
        with open(target, "a", encoding="utf-8") as handle:
            handle.write(text)
    else:
        print(text)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--release-dir", required=True, help="folder holding the downloaded installers")
    parser.add_argument("--tag", required=True)
    parser.add_argument("--repo", required=True, help="owner/name")
    args = parser.parse_args(argv)

    files = sorted(p for p in Path(args.release_dir).iterdir() if p.suffix.lower() in (".exe", ".msi"))
    if not files:
        print(f"::error::No .exe or .msi in {args.release_dir}")
        return 1
    key = os.environ.get("VIRUSTOTAL_API_KEY", "").strip()
    if not key:
        print("::warning::No VIRUSTOTAL_API_KEY (never given to pull requests): the Windows installers were not virus-scanned.")
        write_summary("### Virus scan (Windows installers)\n\n⚠️ Not run: no `VIRUSTOTAL_API_KEY` (the secret is unset, or this is a pull request).\n")
        return 0

    client = VirusTotal(key)
    reports = []
    try:
        for path in files:
            print(f"Scanning {path.name} ...", flush=True)
            reports.append(scan_file(client, path))
    except ScanError as error:
        print(f"::error::{error}")
        write_summary(f"### Virus scan (Windows installers)\n\n❌ {error}\n")
        return 1
    text, failures = render(reports, args.tag, args.repo)
    write_summary(text)
    for report in reports:
        for engine, name in report["others"]:
            print(f"::warning::{report['name']}: {engine} flags it as {name}")
    for failure in failures:
        print(f"::error::{failure}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
