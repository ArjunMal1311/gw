"""A pretend Gemini / OpenAI / ElevenLabs, for trying gw without real keys.

Run: python3 scripts/fake_vendor.py 8092

How each fake key behaves (by its last 4 characters):
  ...BAD1  rejected as an invalid key (vendor's real "bad key" error)
  ...LIM2  every 3rd call is rate limited (429, "retry in 1s")
  anything else  always works

Paths understood:
  POST /v1beta/models/<model>:generateContent        Gemini (x-goog-api-key)
  POST /v1beta/models/<model>:streamGenerateContent  Gemini streaming (?alt=sse)
  POST /v1/chat/completions                          OpenAI (Authorization: Bearer)
  POST /v1/text-to-speech/<voice>                    ElevenLabs (xi-api-key), returns audio
  GET  /_stats                                       calls per key (last 4 chars only)

Model "broken-model" always gets a 400 the gateway can't classify, to show that such
errors are passed through untouched.

Standard library only.
"""

import json
import sys
import threading
from collections import Counter
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

calls = Counter()
lock = threading.Lock()


def gemini_error(code, status, message, details=None):
    return code, {"error": {"code": code, "message": message, "status": status, "details": details or []}}


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):  # keep the output quiet
        pass

    def send_json(self, code, body, extra=None):
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        for name, value in (extra or {}).items():
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(data)

    def key(self):
        h = self.headers
        auth = h.get("authorization", "")
        query = parse_qs(urlparse(self.path).query)
        return (
            h.get("x-goog-api-key")
            or h.get("xi-api-key")
            or (auth[7:] if auth.lower().startswith("bearer ") else "")
            or (query.get("key") or [""])[0]
        )

    def count(self, key):
        with lock:
            calls[key[-4:]] += 1
            return calls[key[-4:]]

    def do_GET(self):
        if self.path == "/_stats":
            with lock:
                self.send_json(200, dict(calls))
        else:
            self.send_json(404, {"error": "not here"})

    def do_POST(self):
        length = int(self.headers.get("content-length", 0))
        body = json.loads(self.rfile.read(length) or b"{}")
        key = self.key()
        n = self.count(key)
        path = urlparse(self.path).path

        if key.endswith("BAD1"):
            if path.startswith("/v1beta/"):
                return self.send_json(*gemini_error(
                    400, "INVALID_ARGUMENT",
                    "API key not valid. Please pass a valid API key.",
                    [{"@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "API_KEY_INVALID"}]))
            if path.startswith("/v1/chat"):
                return self.send_json(401, {"error": {"message": "Incorrect API key provided", "code": "invalid_api_key"}})
            return self.send_json(401, {"detail": {"status": "invalid_api_key", "message": "Invalid API key"}})

        if key.endswith("LIM2") and n % 3 == 0:
            if path.startswith("/v1beta/"):
                return self.send_json(*gemini_error(
                    429, "RESOURCE_EXHAUSTED",
                    "You exceeded your current quota. Please retry in 1.0s.",
                    [{"@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "1s"}]))
            if path.startswith("/v1/chat"):
                return self.send_json(429, {"error": {"message": "Rate limit reached. Please try again in 1s.", "code": "rate_limit_exceeded"}})
            return self.send_json(429, {"detail": {"status": "too_many_concurrent_requests", "message": "Too many concurrent requests"}})

        if path.startswith("/v1beta/models/"):
            model = path.split("/")[3].split(":")[0]
            if model == "broken-model":
                return self.send_json(*gemini_error(400, "INVALID_ARGUMENT", "Invalid JSON payload received."))
            reply = {
                "candidates": [{"content": {"role": "model", "parts": [{"text": f"hello from {model}"}]}, "finishReason": "STOP"}],
                "usageMetadata": {"promptTokenCount": 4, "candidatesTokenCount": 3, "totalTokenCount": 7},
                "modelVersion": model,
            }
            if path.endswith(":streamGenerateContent"):
                return self.stream_gemini(model)
            return self.send_json(200, reply)

        if path == "/v1/chat/completions":
            return self.send_json(200, {
                "id": "chatcmpl-fake", "object": "chat.completion", "created": 0, "model": body.get("model"),
                "choices": [{"index": 0, "message": {"role": "assistant", "content": "hello"}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6},
            })

        if path.startswith("/v1/text-to-speech/"):
            audio = bytes(range(256)) * 4096  # 1 MiB of "audio"
            self.send_response(200)
            self.send_header("content-type", "audio/mpeg")
            self.send_header("content-length", str(len(audio)))
            self.send_header("character-cost", str(len(body.get("text", ""))))
            self.end_headers()
            self.wfile.write(audio)
            return

        self.send_json(404, {"error": f"fake vendor has no {path}"})

    def stream_gemini(self, model):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("transfer-encoding", "chunked")
        self.end_headers()
        for i, word in enumerate(["one ", "two ", "three"]):
            event = {"candidates": [{"content": {"role": "model", "parts": [{"text": word}]}}], "modelVersion": model}
            if i == 2:
                event["candidates"][0]["finishReason"] = "STOP"
            data = f"data: {json.dumps(event)}\r\n\r\n".encode()
            self.wfile.write(f"{len(data):x}\r\n".encode() + data + b"\r\n")
            self.wfile.flush()
        self.wfile.write(b"0\r\n\r\n")


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8092
    print(f"fake vendor on 127.0.0.1:{port}", flush=True)
    ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()
