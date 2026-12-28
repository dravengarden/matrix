-- Also cover a policy saved before the first session was created.
SELECT DISTINCT coalesce(s.session, 'provider ' || d.provider)
FROM service_agent_defaults d LEFT JOIN service_sessions s
 ON json_extract(CAST(s.registration AS TEXT), '$.owner.Person') = d.owner
 AND json_extract(CAST(s.registration AS TEXT), '$.provider') = d.provider
WHERE json_extract(CAST(d.policy AS TEXT), '$.settings') IS NOT NULL
 OR json_extract(CAST(d.policy AS TEXT), '$.memory_tools') IS NOT NULL
 OR json_extract(CAST(d.policy AS TEXT), '$.memory_recall') IS NOT NULL
ORDER BY 1
