WITH source AS (
    SELECT u.id AS usage_id,u.project_id,'ai'::text AS kind,u.id::text AS reference,
           u.provider_cost AS original_amount,upper(u.provider_currency) AS currency
    FROM studio_usage u WHERE u.id=$3 AND u.status IN ('accounted','released')
      AND u.provider_cost ~ '^[0-9]{1,12}(\.[0-9]{1,6})?$' AND upper(u.provider_currency) ~ '^[A-Z]{3}$'
    UNION ALL
    SELECT NULL,r.project_id,'design',$5,$6,$7 FROM studio_service_requests r
    WHERE r.id=$4 AND r.kind='professional'
    UNION ALL
    SELECT usage_id,project_id,kind,reference,original_amount,currency FROM commerce_current_shared_expenses
    WHERE id=$2
), converted AS (
    SELECT *,round(original_amount::numeric*coalesce(($8::text)::numeric,1)*100) AS cents
    FROM source WHERE (currency='CAD')=($8 IS NULL)
), eligible AS (
    SELECT l.line_id,l.weight,c.cents FROM converted c
    JOIN commerce_project_lines l ON l.project_id=c.project_id
    JOIN commerce_orders o ON o.id=l.order_id AND o.status IN ('paid','fulfilled')
    JOIN studio_projects p ON p.id=c.project_id AND p.user_id=l.user_id
    WHERE l.line_id=ANY($11::uuid[]) AND (c.kind='ai' OR l.origin='studio_design')
), weighted AS (
    SELECT *,CASE WHEN sum(weight) OVER ()=0 THEN 1 ELSE weight END AS basis FROM eligible
), shares AS (
    SELECT *,cents*basis AS numerator,sum(basis) OVER () AS denominator FROM weighted
), ranked AS (
    SELECT *,div(numerator,denominator) AS base,
           row_number() OVER (ORDER BY mod(numerator,denominator) DESC,line_id) AS priority FROM shares
), splits AS (
    SELECT line_id,base+CASE WHEN priority<=cents-sum(base) OVER () THEN 1 ELSE 0 END AS cents FROM ranked
)
INSERT INTO commerce_shared_expenses(id,previous,usage_id,project_id,kind,reference,original_amount,currency,
    rate,rate_source,rate_on,allocations,note,actor)
SELECT $1,$2,usage_id,project_id,kind,reference,original_amount,currency,$8::text::numeric,$9,$10,
       (SELECT coalesce(jsonb_agg(to_jsonb(s) ORDER BY line_id),'[]') FROM splits s),$12,$13
FROM converted WHERE cents<=100000000 AND (SELECT count(*) FROM splits)=cardinality($11)
ON CONFLICT DO NOTHING
