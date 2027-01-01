"""Trial: the PC side of the phone connection. It only sends back what it gets.

Run with target/phone-try/py/Scripts/python (its own folder, package iroh 2.0.0):
  pc_echo.py               print a code and wait for the phone
  pc_echo.py CODE          act as the phone, to try it without one
  pc_echo.py CODE relay    the same, but only through a public relay, as when no direct way is found
"""
import asyncio
import pathlib
import sys
import time

from iroh import Endpoint, EndpointAddr, EndpointOptions, EndpointTicket, SecretKey, preset_n0

ALPN = b"nubi/try/0"
LIMIT = 1024
# Kept, so the code in the trial app still finds the PC after a restart. Not in git: target/ is ignored.
KEY = pathlib.Path(__file__).resolve().parents[2] / "target/phone-try/pc.key"


def ways(conn):
    return ", ".join(f"{'relay' if p.is_relay else 'direct'} {p.rtt_ms} ms{' (used)' if p.is_selected else ''}" for p in conn.paths())


def log(text):
    print(time.strftime("%H:%M:%S"), text, flush=True)


async def answer(incoming):
    came = "unknown way"
    try:
        came = f"{await incoming.remote_addr()}, address checked: {await incoming.remote_addr_validated()}"
        conn = await (await incoming.accept()).connect()
        bi = await conn.accept_bi()
        text = await bi.recv().read_to_end(LIMIT)
        await bi.send().write_all(text)
        await bi.send().finish()
        log(f"{conn.remote_id().fmt_short()} sent {len(text)} bytes, {ways(conn)}, came by {came}")
        before = ways(conn)
        await asyncio.wait([asyncio.ensure_future(conn.closed())], timeout=3)
        log(f"  at the end: {ways(conn) or before}")
    except Exception as e:
        log(f"Failed: {e.message() if hasattr(e, 'message') else e!r}, came by {came}")


async def serve():
    if not KEY.exists():
        KEY.write_bytes(SecretKey.generate().to_bytes())
    endpoint = await Endpoint.bind(EndpointOptions(preset=preset_n0(), alpns=[ALPN], secret_key=KEY.read_bytes()))
    try:
        await asyncio.wait_for(endpoint.online(), 15)
    except asyncio.TimeoutError:
        print("No relay reached: only a phone on the same network can connect", flush=True)
    print(EndpointTicket.from_addr(endpoint.addr()), flush=True)
    running = set()
    while (incoming := await endpoint.accept_next()) is not None:
        task = asyncio.create_task(answer(incoming))
        running.add(task)
        task.add_done_callback(running.discard)


async def call(code, relay_only):
    addr = EndpointTicket.from_string(code).endpoint_addr()
    if relay_only:
        addr = EndpointAddr(addr.id(), addr.relay_url(), [])
    endpoint = await Endpoint.bind(EndpointOptions(preset=preset_n0()))
    start = time.perf_counter()
    conn = await endpoint.connect(addr, ALPN)
    bi = await conn.open_bi()
    await bi.send().write_all(b"hello")
    await bi.send().finish()
    text = await bi.recv().read_to_end(LIMIT)
    print(f"Answer: {text.decode()} in {(time.perf_counter() - start) * 1000:.0f} ms, {ways(conn)}")
    conn.close(0, b"")
    await endpoint.close()


asyncio.run(call(sys.argv[1], "relay" in sys.argv[2:]) if len(sys.argv) > 1 else serve())
