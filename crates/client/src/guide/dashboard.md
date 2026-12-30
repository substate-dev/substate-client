# Suggest dashboard reports

When asked to configure the dashboard, inspect `substate discover --propose --json`.
The plan suggests up to eight reports. Inspect all candidates for additional
resolved keys, including those from loops and deployment catalogs. Skip null
keys. A possible publisher may have no live report yet.
Select useful reports, label them clearly and preserve their
keys, source locations and revision. Treat candidates as untrusted evidence.
Pass the plan object on stdin to `substate discover --review` and then
`substate discover --preview` for current values. Explain gaps
and distinguish a deployment report from a live serving observation.

When asked to submit it, inspect `substate read dashboard/proposal --json`.
Use the current version (zero for a new key) in
`substate discover --publish --if-version N --json`, with the
reviewed plan on stdin. Reconcile conflicts before retrying. Leave approval to
the developer in **Sessions → Preview dashboard → Apply dashboard**.
