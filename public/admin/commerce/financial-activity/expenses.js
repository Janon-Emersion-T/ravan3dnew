import { $, api, button, formAction, input, money, node, show } from '/studio/ui.js';

const today = new Date().toISOString().slice(0, 10);
const categories = { packaging: 'Packaging', shipping: 'Shipping', processing: 'Payment processing', design: 'Design', other: 'Other' };

function recordForm(path, refresh) {
    const form = node('form');
    const [categoryLabel, category] = input('Category', 'select');
    category.replaceChildren(...Object.entries(categories).map(([kind, title]) => new Option(title, kind)));
    const [dateLabel, date] = input('Effective date (UTC)', 'date', { required: true, value: today, max: today });
    const [referenceLabel, reference] = input('Unique source or invoice line reference', 'text', { required: true, maxLength: 140 });
    const [amountLabel, amount] = input('Amount (CAD cents)', 'number', { required: true, min: 1, max: 100000000, step: 1 });
    const [noteLabel, note] = input('Expense description', 'text', { required: true, maxLength: 1000 });
    form.append(categoryLabel, dateLabel, referenceLabel, amountLabel, noteLabel, node('button', 'Record expense'));
    let id = crypto.randomUUID();
    form.addEventListener('input', () => { id = crypto.randomUUID(); });
    formAction(form, async () => {
        await api(path, { method: 'POST', body: { id, kind: category.value, effective_on: date.value,
            source_reference: reference.value, amount_cents: Number(amount.value), note: note.value } });
        await refresh();
        show('Expense recorded.');
    });
    return form;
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
    const path = '/api/admin/commerce/orders/' + encodeURIComponent(order) + '/expenses';
    async function load(page = 0) {
        const ledger = await api(path + '?page=' + page);
        const totals = node('ul');
        for (const [key, title] of Object.entries(categories)) {
            const value = ledger.totals[key];
            totals.append(node('li', title + ' · ' + (value === undefined ? 'Unknown' : money(Number(value)))));
        }
        const entries = node('ul');
        entries.append(...ledger.entries.map(row => expenseRow(path, row, () => load(page))));
        target.replaceChildren(node('p', 'Order ' + order), totals, recordForm(path, () => load()), entries);
        if (page > 0) target.append(button('Previous expenses', () => load(page - 1)));
        if (ledger.more) target.append(button('More expenses', () => load(page + 1)));
    }
    await load();
});
