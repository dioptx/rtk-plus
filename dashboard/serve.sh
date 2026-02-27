#!/usr/bin/env bash
# Export RTK gain data and open the dashboard
set -euo pipefail
cd "$(dirname "$0")"

# Export JSON data
rtk gain --all --format json > data.json
echo "Exported $(wc -c < data.json | tr -d ' ') bytes to data.json"

# Start a local HTTP server (needed for fetch to work with file:// protocol)
PORT=9847
echo "Starting server on http://localhost:$PORT"
python3 -m http.server "$PORT" &
SERVER_PID=$!
trap "kill $SERVER_PID 2>/dev/null" EXIT

sleep 0.3
open "http://localhost:$PORT/index.html" 2>/dev/null \
  || xdg-open "http://localhost:$PORT/index.html" 2>/dev/null \
  || echo "Open http://localhost:$PORT/index.html in your browser"

echo "Press Ctrl+C to stop"
wait $SERVER_PID
