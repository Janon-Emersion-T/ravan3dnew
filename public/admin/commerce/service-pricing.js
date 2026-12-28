import { input, node } from '/studio/ui.js';

export function pricingFields(form, membership = true) {
    const details = node('details');
    details.append(node('summary', 'Cost-based pricing'));
    const [toggle, enabled] = input('Use calculated price', 'checkbox');
    const fields = node('fieldset');
    fields.disabled = true;
    enabled.onchange = () => { fields.disabled = !enabled.checked; };
    details.append(toggle, fields);
    const method = node('select');
    method.add(new Option('Markup', 'markup'), new Option('Target margin', 'margin'));
    const label = node('label', 'Method');
    label.append(method);
    fields.append(label);
    const controls = {};
    for (const [key, title] of [
        ['base_cents', 'Base cost'], ['packaging_cents', 'Packaging'], ['overhead_cents', 'Overhead'],
        ['payment_fixed_cents', 'Fixed fee'], ['minimum_cents', 'Minimum price'], ['override_cents', 'Override price'],
        ['rate_basis_points', 'Markup or margin (basis points)'], ['payment_basis_points', 'Fee (basis points)']
    ]) {
        const [wrapper, field] = input(title + (key.endsWith('_cents') ? ' (CAD cents)' : ''), 'number',
            { min: '0', step: '1', required: key !== 'override_cents' });
        if (key !== 'override_cents') field.value = '0';
        fields.append(wrapper);
        controls[key] = field;
    }
    const [reasonLabel, reason] = input('Pricing reason', 'text', { required: true, maxLength: 1000 });
    const [memberLabel, member] = input('Allow membership discount', 'checkbox');
    if (membership) fields.append(memberLabel);
    fields.append(reasonLabel);
    form.insertBefore(details, form.lastElementChild);
    return () => {
        if (!enabled.checked) return undefined;
        const { base_cents, override_cents, ...costs } = controls;
        const policy = { method: method.value, membership_discount: member.checked };
        for (const [key, field] of Object.entries(costs)) policy[key] = Number(field.value);
        return { base_cents: Number(base_cents.value), override_cents: override_cents.value === '' ? null
            : Number(override_cents.value), reason: reason.value, policy };
    };
}
