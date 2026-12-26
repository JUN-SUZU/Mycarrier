SELECT jsonb_build_object(
 'version', version,
 'server', (SELECT jsonb_build_object('hostname',hostname,'ips',ips) FROM server),
 'accounts', COALESCE((SELECT jsonb_agg(jsonb_build_object('id',id,'email',email) ORDER BY email) FROM accounts),'[]'),
 'domains', COALESCE((SELECT jsonb_agg(jsonb_build_object('id',d.id,'name',d.name,
    'dns',d.dns,'dkim_managed',k.domain_id IS NOT NULL) ORDER BY d.name)
    FROM domains d LEFT JOIN dkim_keys k ON k.domain_id=d.id),'[]'),
 'rules', COALESCE((SELECT jsonb_agg(to_jsonb(r) || jsonb_build_object('targets',
    (SELECT jsonb_agg(account_id ORDER BY account_id) FROM targets WHERE rule_id=r.id)
 ) ORDER BY priority) FROM rules r),'[]'),
 'trash', COALESCE((SELECT jsonb_agg(jsonb_build_object('id',id,'email',email,'deleted_at',deleted_at,
    'expires_at',deleted_at + interval '168 hours') ORDER BY deleted_at DESC) FROM trash),'[]')
) FROM revision
