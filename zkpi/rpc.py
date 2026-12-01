"""A Solana RPC client that can only read.

The project's rule is that nothing is sent on any chain but Solana devnet. This client reads
mainnet, so it is built to be unable to send: it asks only the methods in `READ_METHODS`,
it takes no key, and `tests/test_zkpi_rpc.py` fails if a method that sends or signs is ever
added to the list.

An RPC's address can carry a key, so no error or log line here ever holds it.
"""

from __future__ import annotations

import hashlib
import json
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from typing import Any, Callable, Protocol

# Every method the reader may ask. Each returns state and changes nothing.
READ_METHODS = frozenset({
    "getGenesisHash",
    "getEpochInfo",
    "getSupply",
    "getAccountInfo",
    "getProgramAccounts",
    "getSignaturesForAddress",
    "getTransaction",
})

_ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"


def base58(data: bytes) -> str:
    """Bytes in the base 58 the RPC takes for a filter."""
    number = int.from_bytes(data, "big")
    text = ""
    while number:
        number, digit = divmod(number, 58)
        text = _ALPHABET[digit] + text
    return "1" * (len(data) - len(data.lstrip(b"\0"))) + text


class RpcError(RuntimeError):
    """The RPC refused, failed, or answered with something unreadable."""


class Transport(Protocol):
    def post(self, body: bytes) -> bytes: ...


class HttpTransport:
    """POST to one RPC address. The address is kept out of every message."""

    def __init__(self, url: str, timeout: float = 90.0):
        if not url.startswith(("https://", "http://127.0.0.1", "http://localhost")):
            raise RpcError("the RPC address must be https")
        self._url = url
        self._timeout = timeout

    def post(self, body: bytes) -> bytes:
        request = urllib.request.Request(
            self._url, data=body,
            headers={"Content-Type": "application/json", "User-Agent": "kpi-reader/0.1"})
        try:
            with urllib.request.urlopen(request, timeout=self._timeout) as response:
                return response.read()
        except urllib.error.HTTPError as error:
            raise _Refused(error.code) from None
        except (urllib.error.URLError, TimeoutError, OSError) as error:
            reason = getattr(error, "reason", error)
            raise _Refused(None, type(reason).__name__) from None


class _Refused(Exception):
    def __init__(self, status: int | None, what: str = ""):
        super().__init__(what or f"HTTP {status}")
        self.status = status


@dataclass(frozen=True)
class Answer:
    """One request and the bytes that came back, kept whole so it can be hashed and read
    again later."""

    request: dict[str, Any]
    raw: bytes
    result: Any

    @property
    def sha256(self) -> str:
        return hashlib.sha256(self.raw).hexdigest()

    @property
    def slot(self) -> int:
        """The slot the RPC says the answer is of."""
        try:
            return int(self.result["context"]["slot"])
        except (KeyError, TypeError, ValueError):
            raise RpcError(f"{self.request['method']}: the answer names no slot") from None


def result_of(method: str, raw: bytes) -> Any:
    """The `result` of a raw answer. Used when an answer is first read and again when a
    kept one is replayed."""
    try:
        document = json.loads(raw)
    except ValueError:
        raise RpcError(f"{method}: the answer is not JSON") from None
    if not isinstance(document, dict) or "result" not in document:
        message = ""
        if isinstance(document, dict) and isinstance(document.get("error"), dict):
            message = f" ({document['error'].get('code')}: {document['error'].get('message')})"
        raise RpcError(f"{method}: the RPC gave no result{message}")
    return document["result"]


class Rpc:
    """Asks one read method at a time, with a pause between requests and a wait after a
    refusal that usually passes."""

    def __init__(self, transport: Transport, pause_seconds: float = 1.5, retries: int = 5,
                 sleep: Callable[[float], None] = time.sleep):
        self._transport = transport
        self._pause = pause_seconds
        self._retries = retries
        self._sleep = sleep
        self.asked: dict[str, int] = {}

    def ask(self, method: str, params: list[Any]) -> Answer:
        if method not in READ_METHODS:
            raise RpcError(f"{method} is not a method this reader may ask")
        request = {"method": method, "params": params}
        body = json.dumps({"jsonrpc": "2.0", "id": 1, **request}, sort_keys=True).encode()
        last = ""
        for attempt in range(self._retries + 1):
            if attempt:
                self._sleep(min(5.0 * 2 ** (attempt - 1), 60.0))
            self.asked[method] = self.asked.get(method, 0) + 1
            try:
                raw = self._transport.post(body)
            except _Refused as refused:
                last = str(refused)
                if refused.status is not None and refused.status not in (429, 500, 502, 503, 504):
                    break
                continue
            try:
                document = json.loads(raw)
            except ValueError:
                last = "an answer that is not JSON"
                continue
            error = document.get("error") if isinstance(document, dict) else None
            if isinstance(error, dict) and error.get("code") in (429, -32005, -32004, -32016):
                last = f"{error.get('code')}: {error.get('message')}"
                continue
            self._sleep(self._pause)
            return Answer(request, raw, result_of(method, raw))
        raise RpcError(f"{method}: the RPC kept failing ({last})")
