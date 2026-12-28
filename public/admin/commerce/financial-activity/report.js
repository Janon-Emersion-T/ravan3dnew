import { $, api, formAction, node, show } from '/studio/ui.js';

const endpoint = '/api/admin/commerce/financial-activity';
const form = $('filters');
const today = new Date().toISOString().slice(0, 10);
form.elements.start.value = today.slice(0, 8) + '01';
form.elements.end.value = today;
form.elements.start.max = today;
form.elements.end.max = today;
const labels = { sale: 'Sale', refund: 'Refund', discount: 'Promotion discount', manufacturing_expense: 'Manufacturing expense', provider_expense: 'Provider expense', order_expense: 'Order expense',
    catalog: 'Catalog', customized: 'Customized product', studio_manufacturing: 'Studio manufacturing', design: 'Professional design',
    digital: 'Digital product', credits: 'Generation credits', membership: 'Membership', mixed: 'Mixed order' };

function amount(value, currency) {
    if (value === null) return 'Unknown';
    const micros = BigInt(value);
    const magnitude = micros < 0n ? -micros : micros;
    const remainder = (magnitude % 1000000n).toString().padStart(6, '0').replace(/0{1,4}$/, '');
    return `${currency} ${micros < 0n ? '-' : ''}${(magnitude / 1000000n).toLocaleString('en-CA')}.${remainder}`;
}

function table(target, labels, data) {
    if (!data.length) {
        $(target).replaceChildren(node('p', 'No activity matches these filters.'));
        return;
    }
    const grid = node('table');
    const header = grid.createTHead().insertRow();
    for (const label of labels) {
        const heading = node('th', label);
        heading.scope = 'col';
        header.append(heading);
    }
    const body = grid.createTBody();
    for (const values of data) {
        const row = body.insertRow();
        for (const value of values) row.append(node('td', String(value)));
    }
    $(target).replaceChildren(grid);
}

let query;
let page = 0;
async function load(filters, nextPage) {
    show('Loading financial activity…');
    const params = new URLSearchParams(filters);
    params.set('page', nextPage);
    const data = await api(endpoint + '?' + params);
    const receipts = data.summary.filter(row => row.currency === 'CAD' && (row.kind === 'sale' || row.kind === 'refund'));
    $('receipts-panel').hidden = filters.has('kind') || !receipts.length;
    if (!$('receipts-panel').hidden) {
        const total = kind => receipts.filter(row => row.kind === kind)
            .reduce((sum, row) => sum + BigInt(row.amount_micros), 0n);
        const paid = total('sale');
        const refunds = total('refund');
        table('receipts', ['Amount paid', 'Refunds', 'Net received'], [[amount(paid, 'CAD'), amount(refunds, 'CAD'), amount(paid - refunds, 'CAD')]]);
    }
    table('summary', ['Activity', 'Service', 'Recorded amount', 'Recorded tax', 'Shipping charged', 'Unknown amounts'],
        data.summary.map(row => [labels[row.kind], labels[row.stream] ?? row.stream, amount(row.amount_micros, row.currency),
            row.tax_micros === null ? '—' : amount(row.tax_micros, row.currency),
            row.shipping_micros === null ? '—' : amount(row.shipping_micros, row.currency), row.unknown_count]));
    table('activity', ['Date (UTC)', 'Activity', 'Service', 'Amount', 'Date basis', 'Reference'],
        data.entries.map(row => [row.occurred_at.slice(0, 10), labels[row.kind], labels[row.stream] ?? row.stream,
            amount(row.amount_micros, row.currency), row.date_basis, row.reference]));
    query = filters;
    page = nextPage;
    $('previous').disabled = page === 0;
    $('next').disabled = !data.more;
    $('download').disabled = false;
    show('Page ' + (page + 1));
}

function selected() {
    return new URLSearchParams([...new FormData(form)].filter(([, value]) => value !== ''));
}

formAction(form, () => load(selected(), 0));
$('previous').addEventListener('click', () => load(query, page - 1).catch(error => show(error.message, true)));
$('next').addEventListener('click', () => load(query, page + 1).catch(error => show(error.message, true)));
$('download').addEventListener('click', async () => {
    try {
        const response = await fetch(endpoint + '.csv?' + query, { cache: 'no-store' });
        if (!response.ok) throw new Error((await response.json()).error ?? 'Unable to export the report.');
        const url = URL.createObjectURL(await response.blob());
        const link = document.createElement('a');
        link.href = url;
        link.download = 'financial-activity.csv';
        link.click();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
    } catch (error) {
        show(error.message, true);
    }
});
load(selected(), 0).catch(error => show(error.message, true));
