"""Shared transport helpers for the Unix Core fixtures."""

if not __debug__:
    raise SystemExit("Core integration checks require Python assertions")


def write_all(stream, payload):
    # An unbuffered pipe or socket write may consume only a prefix of the frame.
    data = memoryview(payload)
    while data:
        sent = stream.write(data)
        if not sent:
            raise ConnectionError("Core transport closed during write")
        data = data[sent:]
