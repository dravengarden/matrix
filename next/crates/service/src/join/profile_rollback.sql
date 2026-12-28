SELECT session FROM service_agent_bindings
WHERE json_extract(CAST(body AS TEXT), '$.allow_session_override') IS NOT 1
ORDER BY session
