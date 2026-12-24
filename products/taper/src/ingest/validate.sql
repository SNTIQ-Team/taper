SELECT 'municipalities without a postcode' AS problem WHERE (SELECT COUNT(*) FROM gemeinde g
        WHERE NOT EXISTS (SELECT 1 FROM gemeinde_plz p WHERE p.ags = g.ags)
          AND COALESCE(g.kind, '') NOT LIKE '%emeindefreies%')>0
UNION ALL
SELECT 'gaps in court instance positions' AS problem WHERE EXISTS (SELECT plz, ortk, matter, role, COUNT(*), MAX(position)
            FROM court_chain GROUP BY plz, ortk, matter, role
            HAVING COUNT(*) <> MAX(position))
UNION ALL
SELECT 'missing appeal links' AS problem WHERE EXISTS (SELECT cc1.plz, cc1.ortk, cc1.matter FROM court_chain cc1
            JOIN court_chain cc2 ON cc2.plz = cc1.plz AND cc2.ortk = cc1.ortk
              AND cc2.matter = cc1.matter AND cc2.role = 'court'
              AND cc2.position = cc1.position + 1
            WHERE cc1.role = 'court' AND NOT EXISTS (
              SELECT 1 FROM authority_edge e
              WHERE e.from_authority = cc1.authority_id
                AND e.to_authority = cc2.authority_id
                AND e.relation = 'appeal' AND e.matter = cc1.matter)
            LIMIT 5)
UNION ALL
SELECT 'first courts without an address' AS problem WHERE EXISTS (SELECT DISTINCT a.name FROM court_chain cc
            JOIN authority a ON a.id = cc.authority_id
            WHERE cc.position = 1 AND cc.role = 'court'
              AND a.street IS NULL AND a.postal_address IS NULL LIMIT 5)
UNION ALL
SELECT 'parallel primary office assignments' AS problem WHERE EXISTS (SELECT c.area, COUNT(DISTINCT c.authority_id) n
                FROM competence c
                WHERE c.kind IN ('auslaenderbehoerde','jobcenter') AND c.level = 'gemeinde' AND c.rank = 0
                GROUP BY c.kind,c.area HAVING n > 1 AND MIN(CASE WHEN c.kind='jobcenter'
                    AND c.source='pvog' AND c.derivation LIKE 'pvog_parallel_jobcenter_service%'
                    THEN 1 ELSE 0 END) = 0)
UNION ALL
SELECT 'unverified office service' WHERE EXISTS (
    SELECT 1 FROM competence WHERE derivation LIKE 'unverified_jobcenter_service%'
       OR derivation LIKE 'ba_traeger_area_inherited_by_office%')
UNION ALL
SELECT 'self-referential authority edges' AS problem WHERE EXISTS (SELECT e.from_authority, e.relation, a.name
                     FROM authority_edge e
                     JOIN authority a ON a.id=e.from_authority
                     WHERE e.from_authority=e.to_authority
                     LIMIT 5)
UNION ALL
SELECT 'misclassified district institutions' AS problem WHERE EXISTS (SELECT a.id, a.name FROM authority a
                     WHERE a.valid_to IS NULL AND a.kind='landratsamt'
                       AND (a.name NOT GLOB 'Landratsamt *'
                            OR instr(a.name, ' - ') > 0
                            OR EXISTS (
                                SELECT 1 FROM authority_edge e
                                WHERE e.from_authority=a.id
                                  AND e.relation='parent'))
                     LIMIT 5)
UNION ALL
SELECT 'EU relation without official evidence' AS problem WHERE EXISTS (SELECT relation FROM authority_edge
                         WHERE source='eu_curated'
                           AND (source_url IS NULL OR note IS NULL
                                OR source_url NOT LIKE 'https://%europa.eu/%'))
UNION ALL
SELECT 'EU contact information incomplete' AS problem WHERE EXISTS (SELECT a.id, a.name FROM authority a
                         WHERE a.source='eu_curated'
                           AND (a.city IS NULL OR a.postal_address IS NULL
                                OR a.phone IS NULL OR a.source_url IS NULL
                                OR a.source_url NOT LIKE
                                   'https://%europa.eu/%'))
UNION ALL
SELECT 'unqualified EU supervision' AS problem WHERE (SELECT COUNT(*) FROM authority_edge e
                      JOIN authority a ON a.id=e.from_authority
                      JOIN authority b ON b.id=e.to_authority
                      WHERE (a.source='eu_curated' OR b.source='eu_curated')
                        AND e.relation='supervision')>0
UNION ALL
SELECT 'unqualified sectoral oversight' AS problem WHERE (SELECT COUNT(*) FROM authority_edge
                      WHERE source='eu_curated'
                        AND relation='sectoral_oversight'
                        AND lower(note) NOT LIKE
                          '%keine zuständigkeit für deutsche behörden%')>0
UNION ALL
SELECT 'active authorities without an assignment or link' AS problem WHERE (SELECT COUNT(*) FROM authority a WHERE
        a.valid_to IS NULL
          AND NOT EXISTS (SELECT 1 FROM competence c WHERE c.authority_id = a.id)
          AND NOT EXISTS (SELECT 1 FROM court_chain cc WHERE cc.authority_id = a.id)
          AND NOT EXISTS (SELECT 1 FROM authority_edge e
                          WHERE e.from_authority = a.id
                             OR e.to_authority = a.id))>0
UNION ALL
SELECT 'unattributed assignments' AS problem WHERE (SELECT COUNT(*) FROM competence
                        WHERE source IS NULL OR observed_on IS NULL)>0
UNION ALL
SELECT 'unlinked XJustiz court ID' AS problem WHERE (SELECT COUNT(DISTINCT e.value) FROM authority_external_id e
            JOIN court_chain cc ON cc.authority_id = e.authority_id
            WHERE e.scheme = 'xjustiz' AND cc.role = 'court'
              AND NOT EXISTS (SELECT 1 FROM court_authority ca
                              WHERE ca.authority_id = e.authority_id))>0
UNION ALL
SELECT 'missing EU core identity' WHERE (SELECT count(DISTINCT value) FROM authority_external_id WHERE scheme='eu_official' AND value IN ('EP','EUCO','CONSIL','COM','CJEU','CJEU-CJ','CJEU-GC','ECB','ECA','EO','EDPS')) <> 11
UNION ALL
SELECT 'court coverage or caveat missing' WHERE EXISTS (
    SELECT 1 FROM (SELECT 'zivil' AS code UNION ALL SELECT 'familie' UNION ALL SELECT 'mahn' UNION ALL SELECT 'insolv' UNION ALL SELECT 'insolvver' UNION ALL SELECT 'sozial' UNION ALL SELECT 'arbeit' UNION ALL SELECT 'verwaltung') m WHERE (
      (SELECT count(*) FROM jz_place j WHERE NOT EXISTS(SELECT 1 FROM court_chain c WHERE c.plz=j.plz AND c.ortk=j.ortk AND c.matter=m.code AND c.role='court' AND c.position=1)) > 0.01*(SELECT count(*) FROM jz_place)
      OR EXISTS(SELECT 1 FROM jz_place j WHERE NOT EXISTS(SELECT 1 FROM court_chain c WHERE c.plz=j.plz AND c.ortk=j.ortk AND c.matter=m.code AND c.role='court' AND c.position=1)
        AND NOT EXISTS(SELECT 1 FROM caveat v WHERE v.scope_level='jz_place' AND v.scope_key=j.plz||'|'||j.ortk AND v.matter=m.code))
   ))
UNION ALL
SELECT 'unclassified district institutions' WHERE EXISTS (SELECT a.id, a.name FROM authority a
                     WHERE a.valid_to IS NULL AND a.kind='sonstige'
                       AND a.name GLOB 'Landratsamt *'
                       AND instr(a.name, ' - ') = 0
                       AND NOT EXISTS (
                           SELECT 1 FROM authority_edge e
                           WHERE e.from_authority=a.id
                             AND e.relation='parent')
                     LIMIT 5)
UNION ALL
SELECT 'incorrect EU institution classification' WHERE EXISTS (SELECT a.id, a.kind, a.name FROM authority a
                         WHERE a.source='eu_curated'
                           AND a.kind NOT IN
                             ('eu_institution','eu_body','eu_court'))
UNION ALL
SELECT 'EU edge lacking an EU endpoint' WHERE EXISTS (SELECT e.from_authority, e.to_authority, e.relation
                         FROM authority_edge e
                         JOIN authority a ON a.id=e.from_authority
                         JOIN authority b ON b.id=e.to_authority
                         WHERE (a.source='eu_curated' OR b.source='eu_curated')
                           AND (a.source<>'eu_curated' OR b.source<>'eu_curated'));
