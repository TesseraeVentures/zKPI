"""The reader's RPC client can only read, and never gives its address away."""

import json

import pytest

from zkpi import rpc as rpc_module
from zkpi.rpc import HttpTransport, Rpc, RpcError, base58
from tests.zkpi_support import answer


def test_the_reader_may_ask_only_these_methods():
    # The rule is that nothing is sent on any chain but Solana devnet, and this client
    # reads mainnet. Adding a method here is a decision, so the list is spelled out.
    assert rpc_module.READ_METHODS == {
        "getGenesisHash", "getEpochInfo", "getSupply", "getAccountInfo", "getProgramAccounts",
        # since 29 November 2026, for what a protocol collects (zkpi/collect.py): an
        # account's list of transactions and one transaction. Both only read
        "getSignaturesForAddress", "getTransaction"}


def test_no_method_it_may_ask_sends_signs_or_asks_for_funds():
    for method in rpc_module.READ_METHODS:
        assert method.startswith("get")
        # an account's list of signatures is read, and nothing is signed by reading it
        name = method.lower().replace("getsignaturesforaddress", "get-list")
        for word in ("send", "simulate", "request", "airdrop", "sign"):
            assert word not in name


class Counting:
    def __init__(self, answers):
        self.answers = list(answers)
        self.bodies = []

    def post(self, body):
        self.bodies.append(json.loads(body))
        made = self.answers.pop(0)
        if isinstance(made, Exception):
            raise made
        return made


@pytest.mark.parametrize("method", ["sendTransaction", "simulateTransaction", "requestAirdrop",
                                    "getBlock", "sendRawTransaction"])
def test_a_method_off_the_list_is_refused_before_anything_is_sent(method):
    transport = Counting([])
    with pytest.raises(RpcError, match="not a method this reader may ask"):
        Rpc(transport).ask(method, [])
    assert transport.bodies == []


def test_an_answer_keeps_its_bytes_its_hash_and_its_slot():
    raw = answer({"context": {"slot": 7}, "value": {"total": 5}})
    got = Rpc(Counting([raw]), pause_seconds=0, sleep=lambda s: None).ask("getSupply", [{}])
    assert got.raw == raw and got.slot == 7
    import hashlib
    assert got.sha256 == hashlib.sha256(raw).hexdigest()
    assert got.request == {"method": "getSupply", "params": [{}]}


def test_a_refusal_that_usually_passes_is_waited_out():
    waits = []
    limited = json.dumps({"jsonrpc": "2.0", "id": 1,
                          "error": {"code": 429, "message": "Too many requests"}}).encode()
    transport = Counting([rpc_module._Refused(429), limited, b"not json", answer("ok")])
    got = Rpc(transport, pause_seconds=0, sleep=waits.append).ask("getGenesisHash", [])
    assert got.result == "ok"
    assert waits[:3] == [5.0, 10.0, 20.0]
    assert len(transport.bodies) == 4


def test_it_gives_up_after_its_retries_and_says_which_method():
    transport = Counting([rpc_module._Refused(503)] * 3)
    with pytest.raises(RpcError, match="getEpochInfo: the RPC kept failing"):
        Rpc(transport, retries=2, sleep=lambda s: None).ask("getEpochInfo", [])


def test_a_refusal_that_will_not_pass_is_not_asked_again():
    transport = Counting([rpc_module._Refused(403), answer("never read")])
    with pytest.raises(RpcError):
        Rpc(transport, sleep=lambda s: None).ask("getEpochInfo", [])
    assert len(transport.bodies) == 1


def test_an_error_the_rpc_states_is_reported_without_a_retry():
    wrong = json.dumps({"jsonrpc": "2.0", "id": 1,
                        "error": {"code": -32602, "message": "Invalid params"}}).encode()
    transport = Counting([wrong])
    with pytest.raises(RpcError, match="Invalid params"):
        Rpc(transport, sleep=lambda s: None).ask("getSupply", [])
    assert len(transport.bodies) == 1


def test_the_address_is_never_in_an_error():
    secret = "https://127.0.0.1:9/?api-key=SECRET-KEY-VALUE"
    transport = HttpTransport(secret, timeout=0.5)
    with pytest.raises(RpcError) as caught:
        Rpc(transport, retries=1, sleep=lambda s: None).ask("getGenesisHash", [])
    assert "SECRET" not in str(caught.value) and "127.0.0.1" not in str(caught.value)
    assert "SECRET" not in repr(caught.value)


def test_a_plain_http_address_is_refused():
    with pytest.raises(RpcError, match="must be https"):
        HttpTransport("http://example.com/rpc")


def test_base58_is_solanas():
    # eight zero bytes and a known address
    assert base58(b"\0" * 2) == "11"
    assert base58(bytes.fromhex("00" * 32)) == "1" * 32
    assert base58(b"\x01") == "2" and base58(b"\x00") == "1"
    assert base58((1098).to_bytes(8, "little")) == base58(b"\x4a\x04\0\0\0\0\0\0")
