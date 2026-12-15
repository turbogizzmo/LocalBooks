"""Unit tests for virus_scan.py. Run: python -I -m unittest discover -s .github/release-check -p 'test_*.py'

No test talks to VirusTotal: the client is a fake, or its HTTP opener is.
"""

import io
import json
import os
import sys
import tempfile
import unittest
import urllib.error
from contextlib import redirect_stdout
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import virus_scan  # noqa: E402

CLEAN = {"Microsoft": {"category": "undetected", "result": None}, "Other": {"category": "harmless"}}
FLAGGED = {
    "Microsoft": {"category": "malicious", "result": "Trojan:Win32/Wacatac.B!ml"},
    "Zeta": {"category": "suspicious", "result": None},
    "Alpha": {"category": "malicious", "result": "Gen:Heur"},
    "Quiet": {"category": "undetected"},
}


class FakeClient:
    def __init__(self, known, results, pending=1):
        self.is_known, self.results, self.pending = known, results, pending
        self.calls, self.slept = [], 0

    def known(self, sha256):
        self.calls.append("known")
        return self.is_known

    def reanalyse(self, sha256):
        self.calls.append("reanalyse")
        return "analysis-1"

    def upload(self, path):
        self.calls.append("upload")
        return "analysis-1"

    def analysis(self, analysis_id):
        self.calls.append("analysis")
        if self.pending > 0:
            self.pending -= 1
            return {"status": "queued"}
        return {"status": "completed", "results": self.results}

    def sleep(self, seconds):
        self.slept += seconds


class Response(io.BytesIO):
    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return False


def installer(folder, name="Tillhouse_1.0.0_x64-setup.exe", data=b"installer bytes"):
    path = Path(folder) / name
    path.write_bytes(data)
    return path


class Judge(unittest.TestCase):
    def test_clean(self):
        self.assertEqual(virus_scan.judge(CLEAN), ("clean", "undetected", []))

    def test_flagged_names_the_detection_and_sorts_the_other_engines(self):
        status, label, others = virus_scan.judge(FLAGGED)
        self.assertEqual((status, label), ("flagged", "Trojan:Win32/Wacatac.B!ml"))
        self.assertEqual(others, [("Alpha", "Gen:Heur"), ("Zeta", "suspicious")])

    def test_a_timeout_or_a_missing_engine_is_not_a_pass(self):
        self.assertEqual(virus_scan.judge({"Microsoft": {"category": "timeout"}})[0], "no-verdict")
        self.assertEqual(virus_scan.judge({"Other": {"category": "harmless"}})[:2], ("no-verdict", "no answer"))

    def test_other_engines_alone_do_not_flag(self):
        results = {"Microsoft": {"category": "undetected"}, "Alpha": {"category": "malicious", "result": "X"}}
        self.assertEqual(virus_scan.judge(results), ("clean", "undetected", [("Alpha", "X")]))


class ScanFile(unittest.TestCase):
    def test_an_unknown_file_is_uploaded_and_polled(self):
        with tempfile.TemporaryDirectory() as folder:
            client = FakeClient(known=False, results=CLEAN)
            report = virus_scan.scan_file(client, installer(folder))
        self.assertEqual(client.calls, ["known", "upload", "analysis", "analysis"])
        self.assertEqual(client.slept, virus_scan.POLL_SECONDS)
        self.assertEqual(report["status"], "clean")
        self.assertEqual(len(report["sha256"]), 64)

    def test_a_known_file_is_analysed_again_not_uploaded(self):
        with tempfile.TemporaryDirectory() as folder:
            client = FakeClient(known=True, results=FLAGGED, pending=0)
            report = virus_scan.scan_file(client, installer(folder))
        self.assertEqual(client.calls, ["known", "reanalyse", "analysis"])
        self.assertEqual(report["status"], "flagged")

    def test_an_analysis_that_never_finishes_is_an_error(self):
        ticks = iter(range(0, 10**6, virus_scan.POLL_LIMIT_SECONDS))
        with tempfile.TemporaryDirectory() as folder:
            client = FakeClient(known=False, results=CLEAN, pending=10**6)
            with self.assertRaises(virus_scan.ScanError):
                virus_scan.scan_file(client, installer(folder), clock=lambda: next(ticks))


class Client(unittest.TestCase):
    def client(self, answers):
        self.requests = []

        def opener(request, timeout):
            self.requests.append(request)
            answer = answers.pop(0)
            if isinstance(answer, int):
                raise urllib.error.HTTPError(request.full_url, answer, "", {}, io.BytesIO())
            return Response(json.dumps(answer).encode())

        return virus_scan.VirusTotal("secret-key", sleep=lambda seconds: None, opener=opener)

    def test_not_found_means_unknown(self):
        self.assertFalse(self.client([404]).known("abc"))
        self.assertEqual(self.requests[0].get_header("X-apikey"), "secret-key")

    def test_rate_limit_is_retried(self):
        self.assertTrue(self.client([429, {"data": {}}]).known("abc"))
        self.assertEqual(len(self.requests), 2)

    def test_errors_never_carry_the_key(self):
        with self.assertRaises(virus_scan.ScanError) as raised:
            self.client([500]).known("abc")
        self.assertIn("HTTP 500", str(raised.exception))
        self.assertNotIn("secret-key", str(raised.exception))

    def test_upload_sends_the_file_as_multipart(self):
        with tempfile.TemporaryDirectory() as folder:
            analysis = self.client([{"data": {"id": "a1"}}]).upload(installer(folder, data=b"PAYLOAD"))
        request = self.requests[0]
        self.assertEqual(analysis, "a1")
        self.assertEqual(request.full_url, f"{virus_scan.API}/files")
        self.assertIn(b"PAYLOAD", request.data)
        self.assertIn(b'filename="Tillhouse_1.0.0_x64-setup.exe"', request.data)
        self.assertTrue(request.get_header("Content-type").startswith("multipart/form-data; boundary="))

    def test_a_large_file_asks_for_an_upload_address(self):
        limit = virus_scan.DIRECT_UPLOAD_LIMIT
        virus_scan.DIRECT_UPLOAD_LIMIT = 3
        try:
            with tempfile.TemporaryDirectory() as folder:
                self.client([{"data": "https://upload.example/x"}, {"data": {"id": "a2"}}]).upload(installer(folder))
        finally:
            virus_scan.DIRECT_UPLOAD_LIMIT = limit
        self.assertEqual([r.full_url for r in self.requests], [f"{virus_scan.API}/files/upload_url", "https://upload.example/x"])


class Report(unittest.TestCase):
    def report(self, status, label, others=()):
        return {"name": "app-setup.exe", "sha256": "ab" * 32, "status": status, "label": label, "others": list(others)}

    def test_clean_report_has_no_failures(self):
        text, failures = virus_scan.render([self.report("clean", "undetected")], "v1.0.0", "owner/repo")
        self.assertEqual(failures, [])
        self.assertIn("✅ clean", text)
        self.assertNotIn("wdsi", text)

    def test_flagged_report_fails_and_carries_the_submission_text(self):
        flagged = self.report("flagged", "Trojan:Win32/Wacatac.B!ml", [("Alpha", "Gen:Heur")])
        text, failures = virus_scan.render([flagged], "v1.0.0", "owner/repo")
        self.assertEqual(len(failures), 1)
        for expected in ("Alpha: Gen:Heur", virus_scan.SUBMISSION_URL, "SHA-256: " + "ab" * 32, "releases/tag/v1.0.0"):
            self.assertIn(expected, text)

    def test_no_verdict_fails(self):
        _, failures = virus_scan.render([self.report("no-verdict", "timeout")], "v1.0.0", "owner/repo")
        self.assertIn("run the job again", failures[0])


class Main(unittest.TestCase):
    def run_main(self, folder):
        output = io.StringIO()
        with redirect_stdout(output):
            code = virus_scan.main(["--release-dir", str(folder), "--tag", "v1.0.0", "--repo", "owner/repo"])
        return code, output.getvalue()

    def setUp(self):
        self.saved = {name: os.environ.pop(name, None) for name in ("VIRUSTOTAL_API_KEY", "GITHUB_STEP_SUMMARY")}

    def tearDown(self):
        for name, value in self.saved.items():
            if value is not None:
                os.environ[name] = value

    def test_without_a_key_nothing_is_sent_and_the_step_warns(self):
        with tempfile.TemporaryDirectory() as folder:
            installer(folder)
            code, output = self.run_main(folder)
        self.assertEqual(code, 0)
        self.assertIn("::warning::", output)

    def test_no_installers_is_an_error(self):
        with tempfile.TemporaryDirectory() as folder:
            code, output = self.run_main(folder)
        self.assertEqual(code, 1)
        self.assertIn("::error::", output)


if __name__ == "__main__":
    unittest.main()
