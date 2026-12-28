import { $, api, formAction, input, node, show } from '/studio/ui.js';

const endpoint = '/api/admin/commerce/documents/settings';
const fields = [
    ['business_name', 'Business name', 'text', { required: true, maxLength: 120 }],
    ['address', 'Business address', 'text', { maxLength: 260 }],
    ['registration', 'Business registration number', 'text', { maxLength: 100 }],
    ['tax_number', 'Tax registration number', 'text', { maxLength: 100 }],
    ['accent', 'Heading colour', 'color', {}],
    ['invoice_prefix', 'Invoice prefix', 'text'],
    ['receipt_prefix', 'Receipt prefix', 'text'],
    ['refund_prefix', 'Refund confirmation prefix', 'text'],
    ['credit_prefix', 'Credit note prefix', 'text'],
    ['quotation_prefix', 'Quotation prefix', 'text'],
    ['purchase_order_prefix', 'Purchase order prefix', 'text'],
    ['partner_statement_prefix', 'Partner statement prefix', 'text'],
];

async function load() {
    const settings = await api(endpoint);
    const form = node('form');
    const controls = fields.map(([key, title, type, options]) => {
        const [label, control] = input(title, type, {
            ...(options ?? { required: true, maxLength: 12, pattern: '[A-Z0-9]{1,12}' }),
            value: settings[key],
            name: key,
        });
        form.append(label);
        return control;
    });
    form.append(node('button', 'Save document settings'));
    formAction(form, async () => {
        const values = Object.fromEntries(controls.map(control => [control.name, control.value]));
        await api(endpoint, { method: 'POST', body: { ...values, revision: settings.revision } });
        await load();
        show('Document settings saved.');
    });
    $('document-settings').replaceChildren(form);
}

load().catch(error => show(error.message, true));
