#!/bin/sh
# Tells bbedward/prune's workflows whether the Mac mini runner can take a job: sets the repo
# variable MACMINI to "<unix time> <status> <busy>" (e.g. "1797020000 online false").
# Run every minute on the Mac mini by a launchd agent (~/Library/LaunchAgents/eat.prune.macmini-heartbeat.plist).
export PATH=/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin
state=$(gh api repos/bbedward/prune/actions/runners --jq '.runners[] | select(.name == "macmini") | "\(.status) \(.busy)"' 2>/dev/null)
[ -n "$state" ] || state="offline false"
gh variable set MACMINI -R bbedward/prune --body "$(date +%s) $state" >/dev/null 2>&1
