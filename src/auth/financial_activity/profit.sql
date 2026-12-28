WITH sales AS MATERIALIZED (
    SELECT * FROM commerce_profit_sales
    WHERE occurred_at >= ($1::date::timestamp AT TIME ZONE 'UTC')
      AND occurred_at < (($2::date+1)::timestamp AT TIME ZONE 'UTC')
      AND ($3::uuid IS NULL OR customer_id=$3)
), costs AS (
    SELECT s.order_id, sum(c.confirmed_cents) AS total, count(c.confirmed_cents)=count(*) AS complete,
           max(c.confirmed_cents) FILTER (WHERE kind='manufacturing') AS manufacturing,
           max(c.observed_cents) FILTER (WHERE kind='ai') AS ai
    FROM sales s JOIN commerce_reviewed_costs c USING(order_id) GROUP BY s.order_id
), lines AS (
    SELECT s.*,l.id AS line_id,l.unit_cents::numeric*l.quantity AS price,
           CASE $4::text WHEN 'product' THEN l.product_id::text WHEN 'variant' THEN l.variant_id::text
               WHEN 'customer' THEN s.customer_id::text WHEN 'order' THEN s.order_id::text
               ELSE CASE l.origin WHEN 'catalog_product' THEN 'catalog' WHEN 'catalog_variant' THEN 'catalog'
                    WHEN 'catalog_customized' THEN 'customized' WHEN 'studio_model' THEN 'studio_manufacturing'
                    WHEN 'studio_design' THEN 'design' WHEN 'studio_digital' THEN 'digital'
                    WHEN 'studio_credits' THEN 'credits' ELSE 'other' END END AS dimension,
           coalesce(a.expense,0)+coalesce(m.cents,0) AS expense,coalesce(a.ai,0) AS ai,
           coalesce(m.cents,0) AS manufacturing
    FROM sales s JOIN commerce_order_lines l ON l.order_id=s.order_id
    LEFT JOIN commerce_supplier_line_costs m ON m.line_id=l.id
    LEFT JOIN LATERAL (
        SELECT sum(cents) AS expense,sum(cents) FILTER (WHERE kind='ai') AS ai
        FROM commerce_order_expense_allocations WHERE line_id=l.id
    ) a ON true
), split AS (
    SELECT *,sum(price) OVER w AS order_price,sum(expense) OVER w AS order_cost,
           count(*) OVER w AS line_count FROM lines WINDOW w AS (PARTITION BY order_id)
), per_order AS (
    SELECT order_id,dimension,count(*) AS lines,
        CASE WHEN count(*)=max(line_count) THEN max(revenue)
             WHEN max(revenue)=max(order_price) AND max(shipping_cents)=0 AND max(subtotal_cents)=max(order_price)
             THEN sum(price) END AS revenue,
        CASE WHEN count(*)=max(line_count) THEN max(estimate) END AS estimate,
        CASE WHEN count(*)=max(line_count) THEN max(quoted) END AS quoted,
        CASE WHEN count(*)=max(line_count) THEN max(supplier_estimate) END AS supplier_estimate,
        sum(expense) AS expense,max(order_cost) AS order_cost,sum(ai) AS ai,sum(manufacturing) AS manufacturing
    FROM split GROUP BY order_id,dimension
), verified AS (
    SELECT p.*,CASE WHEN c.complete AND c.total=p.order_cost THEN p.revenue-p.expense END AS actual,
        CASE WHEN c.manufacturing IS NOT NULL THEN p.manufacturing END AS supplier_actual
    FROM per_order p JOIN costs c USING(order_id)
    WHERE dimension IS NOT NULL AND ($5::text IS NULL OR dimension=$5)
), totals AS (
    SELECT dimension,count(*) AS orders,sum(lines) AS lines,count(*)-count(actual) AS incomplete,
           count(*)-count(estimate) AS missing_estimates,
           CASE WHEN count(revenue)=count(*) THEN sum(revenue) END AS revenue,
           CASE WHEN count(actual)=count(*) THEN sum(actual) END AS actual,
           CASE WHEN count(estimate)=count(*) THEN sum(estimate) END AS estimate,
           CASE WHEN count(quoted)=count(*) THEN sum(quoted) END AS quoted,
           CASE WHEN count(supplier_actual)=count(*) THEN sum(supplier_actual) END AS supplier_actual,
           CASE WHEN count(supplier_estimate)=count(*) THEN sum(supplier_estimate) END AS supplier_estimate,
           sum(ai) AS ai
    FROM verified GROUP BY dimension
), rows AS (
    SELECT dimension,orders,lines,incomplete,missing_estimates,revenue::text AS revenue_cents,
           estimate::text AS estimated_cents,actual::text AS actual_cents,(actual-estimate)::text AS variance_cents,
           div(estimate*10000,nullif(quoted,0))::text AS estimated_margin_bps,
           div(actual*10000,nullif(revenue,0))::text AS actual_margin_bps,
           supplier_estimate::text AS manufacturing_estimate_cents,supplier_actual::text AS manufacturing_actual_cents,
           (supplier_actual-supplier_estimate)::text AS manufacturing_variance_cents,ai::text AS allocated_ai_cents
    FROM totals ORDER BY dimension LIMIT $6 OFFSET $7
), unallocated AS (
    SELECT f.reference, f.currency, f.amount_micros,e.cad_cents
    FROM commerce_financial_activity f LEFT JOIN commerce_current_shared_expenses e
        ON f.reference=coalesce(e.usage_id,e.id)::text
    WHERE (f.kind='provider_expense' AND (e.id IS NULL OR e.allocations='[]')
           OR f.kind='order_expense' AND e.kind='design' AND e.allocations='[]')
      AND occurred_at >= ($1::date::timestamp AT TIME ZONE 'UTC')
      AND occurred_at < (($2::date+1)::timestamp AT TIME ZONE 'UTC')
      AND ($3::uuid IS NULL OR f.customer_id=$3)
)
SELECT jsonb_build_object('entries',(SELECT coalesce(jsonb_agg(to_jsonb(rows) ORDER BY dimension),'[]') FROM rows),
    'unallocated',(SELECT coalesce(jsonb_agg(to_jsonb(u) ORDER BY currency),'[]') FROM (
        SELECT currency,count(*) AS charges,count(*)-count(cad_cents) AS unresolved,
            CASE WHEN count(amount_micros)=count(*) THEN trunc(sum(amount_micros))::text END AS amount_micros,
            CASE WHEN count(cad_cents)=count(*) THEN sum(cad_cents)::text END AS converted_cents
        FROM unallocated GROUP BY currency
    ) u))
