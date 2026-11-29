---
name: diagnose-crash
description: Explain a specific local application crash from systemd coredump metadata.
---
Use the supplied numeric PID with `coredumpctl info PID`. Check the timestamp, executable and signal against the notification. If debug information is available, inspect the thread backtrace using `coredumpctl debug PID --debugger-arguments="-batch -ex bt"`. Report the first relevant application frame, the supporting evidence and any missing symbols. Keep the investigation read-only.
