import { $, api, button, formAction, input, money, node, show } from '/studio/ui.js';

const today = new Date().toISOString().slice(0, 10);
const categories = { packaging: 'Packaging', shipping: 'Shipping', processing: 'Payment processing', design: 'Design', other: 'Other' };

function recordForm(path, lines, refresh) {
    const form = node('form');
    const [categoryLabel, category] = input('Category', 'select');
    category.replaceChildren(...Object.entries(categories).map(([kind, title]) => new Option(title, kind)));
    const [lineLabel, line] = input('Allocate to', 'select');
    line.replaceChildren(new Option('Entire order, weighted by line price', ''), ...lines.map(row => new Option(row.name, row.id)));
    const [dateLabel, date] = input('Effective date (UTC)', 'date', { required: true, value: today, max: today });
    const [referenceLabel, reference] = input('Unique source or invoice line reference', 'text', { required: true, maxLength: 140 });
    const [amountLabel, amount] = input('Amount (CAD cents)', 'number', { required: true, min: 1, max: 100000000, step: 1 });
    const [noteLabel, note] = input('Expense description', 'text', { required: true, maxLength: 1000 });
    form.append(categoryLabel, lineLabel, dateLabel, referenceLabel, amountLabel, noteLabel, node('button', 'Record expense'));
    let id = crypto.randomUUID();
    form.addEventListener('input', () => { id = crypto.randomUUID(); });
    formAction(form, async () => {
        await api(path, { method: 'POST', body: { id, kind: category.value, effective_on: date.value,
            source_reference: reference.value, amount_cents: Number(amount.value), note: note.value, line_id: line.value || null } });
        await refresh();
        show('Expense recorded.');
    });
    return form;
}

const costLabels = { ...categories, ai: 'AI usage', manufacturing: 'Manufacturing' };
const costStates = { unknown: 'Unknown', confirmed_zero: 'Confirmed zero', not_applicable: 'Not applicable', complete: 'Recorded costs complete' };

function contributionPanel(path, data, lines, refresh) {
    const section = node('section');
    section.append(node('h3', 'Order contribution'));
    if (data.net_revenue_cents !== null) section.append(node('p', 'Net revenue excluding tax ' + money(data.net_revenue_cents)));
    if (data.refund_tax_pending) section.append(node('p', 'Refund tax attribution is pending.'));
    section.append(node('p', data.actual_contribution_cents === null ? 'Actual contribution incomplete.'
        : 'Actual contribution ' + money(Number(data.actual_contribution_cents))));
    if (data.actual_margin_basis_points !== null) section.append(node('p', 'Actual contribution margin ' + Number(data.actual_margin_basis_points) / 100 + '%'));
    if (data.quote_estimate) {
        const estimate = data.quote_estimate;
        section.append(node('p', 'Original quote estimated contribution ' + money(estimate.contribution_cents)
            + (estimate.margin_basis_points === null ? '' : ' · ' + Number(estimate.margin_basis_points) / 100 + '% margin')));
    }
    const list = node('ul');
    for (const row of data.categories) {
        const { cost, confirmed_cents: confirmed } = row;
        const item = node('li');
        item.append(node('p', costLabels[cost.kind] + ' · ' + (confirmed === null ? 'Unconfirmed' : money(confirmed))
            + (cost.observed_cents === null ? '' : ' · Recorded ' + money(cost.observed_cents))));
        const form = node('form');
        const [stateLabel, state] = input('Cost state', 'select');
        const options = Object.entries(costStates).filter(([key]) => key === 'unknown' || (!cost.unresolved_source
            && (key === 'complete' ? cost.observed_cents !== null : cost.observed_cents === null)));
        state.replaceChildren(...options.map(([key, label]) => new Option(label, key, false, key === cost.review_state)));
        const [noteLabel, note] = input('Review reason', 'text', { required: true, maxLength: 1000 });
        form.append(stateLabel, noteLabel, node('button', 'Save cost state'));
        const review = node('details');
        review.append(node('summary', 'Review ' + costLabels[cost.kind].toLowerCase()), form);
        item.append(review);
        let id = crypto.randomUUID();
        form.addEventListener('input', () => { id = crypto.randomUUID(); });
        formAction(form, async () => {
            await api(path + '/cost-reviews/' + cost.kind, { method: 'POST', body: { id, state: state.value, note: note.value } });
            await refresh();
            show('Cost review saved.');
        });
        list.append(item);
    }
    section.append(list);
    if (data.allocations.length) {
        const allocations = node('ul');
        const names = new Map(lines.map(line => [line.id, line.name]));
        for (const row of data.allocations) allocations.append(node('li', `${names.get(row.line_id) ?? row.line_id} · ${costLabels[row.kind]} · ${money(row.allocated_cents)}`));
        section.append(node('h4', 'Recorded expense allocations'), allocations);
    }
    return section;
}

function expenseRow(path, row, refresh) {
    const item = node('li');
    item.append(node('p', `${row.effective_on} · ${categories[row.kind]} · ${money(row.amount_cents)} · ${row.source_reference}`),
        node('p', row.note));
    if (row.reversed || row.reverses) {
        item.append(node('p', row.reverses ? 'Reversal' : 'Reversed'));
        return item;
    }
    const form = node('form');
    const [dateLabel, date] = input('Reversal date (UTC)', 'date', { required: true, value: today, min: row.effective_on, max: today });
    const [noteLabel, note] = input('Reason for reversal', 'text', { required: true, maxLength: 1000 });
    form.append(dateLabel, noteLabel, node('button', 'Record reversal'));
    const details = node('details');
    details.append(node('summary', 'Reverse expense'), form);
    item.append(details);
    let id = crypto.randomUUID();
    form.addEventListener('input', () => { id = crypto.randomUUID(); });
    formAction(form, async () => {
        await api(path + '/' + row.id + '/reverse', { method: 'POST', body: { id, effective_on: date.value, note: note.value } });
        await refresh();
        show('Expense reversal recorded.');
    });
    return item;
}

const lookup = $('expense-order');
formAction(lookup, async () => {
    const target = $('expense-ledger');
    target.replaceChildren();
    const order = lookup.elements.order.value.trim();
    const root = '/api/admin/commerce/orders/' + encodeURIComponent(order);
    const path = root + '/expenses';
    async function load(page = 0) {
        const ledger = await api(path + '?page=' + page);
        const totals = node('ul');
        for (const [key, title] of Object.entries(categories)) {
            const value = ledger.totals[key];
            totals.append(node('li', title + ' · ' + (value === undefined ? 'Unknown' : money(Number(value)))));
        }
        const entries = node('ul');
        entries.append(...ledger.entries.map(row => expenseRow(path, row, () => load(page))));
        target.replaceChildren(node('p', 'Order ' + order), totals, recordForm(path, ledger.lines, () => load()), entries);
        if (page > 0) target.append(button('Previous expenses', () => load(page - 1)));
        if (ledger.more) target.append(button('More expenses', () => load(page + 1)));
        try {
            target.append(contributionPanel(root, await api(root + '/contribution'), ledger.lines, () => load(page)));
        } catch (error) {
            target.append(node('p', error.message));
        }
    }
    await load();
});
