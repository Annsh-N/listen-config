import asyncio
from pathlib import Path

from listen_config import Policy, Session, control_sink


async def main() -> None:
    writer: asyncio.Queue[object] = asyncio.Queue(maxsize=64)
    sink = control_sink(writer.put_nowait, lambda: not writer.full())
    policy = Policy.from_yaml(Path("examples/automation.yaml").read_text())
    session = Session(policy, sink)
    plan = session.connection_plan()
    # The host opens its authenticated WebSocket using plan.query_pairs.
    session.transport_opened(plan.epoch)
    gate = session.before_audio()
    if gate.status == "allowed":
        await writer.put(b"one host-owned audio chunk")


asyncio.run(main())
