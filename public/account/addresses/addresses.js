'use strict';

const addressApi = '/api/account/addresses';
const addressForm = document.getElementById('address-form');
const addressList = document.getElementById('address-list');
const addressStatus = document.getElementById('address-status');
const addressTitle = document.getElementById('address-title');
let editing;

async function addressRequest(path = '', method = 'GET', data) {
    const response = await fetch(addressApi + path, {
        cache:'no-store', method, headers:data ? {'Content-Type':'application/json'} : undefined,
        body:data ? JSON.stringify(data) : undefined,
    });
    if (response.status === 401) {
        location.assign('/login/?next=' + encodeURIComponent(location.pathname));
        throw new Error('Sign in to manage your addresses.');
    }
    if (!response.ok) throw new Error((await response.json().catch(() => ({}))).error ?? 'The address request failed.');
    return response.status === 204 ? null : response.json();
}

async function refreshAddresses() {
    const entries = await addressRequest();
    addressList.replaceChildren();
    if (!entries.length) addressList.textContent = 'No saved addresses.';
    for (const entry of entries) {
        const section = document.createElement('section');
        const title = document.createElement('h3');
        title.textContent = entry.label + (entry.is_default ? ' (default)' : '');
        const line = document.createElement('p');
        line.textContent = [entry.recipient,entry.line1,entry.line2,entry.city,entry.province,entry.postal_code].filter(Boolean).join(', ');
        const edit = document.createElement('button');
        edit.textContent = 'Edit ' + entry.label;
        edit.addEventListener('click', () => {
            editing = entry.id;
            addressTitle.textContent = 'Edit address';
            for (const field of addressForm.elements) {
                if (!field.name) continue;
                if (field.type === 'checkbox') field.checked = Boolean(entry[field.name]);
                else field.value = entry[field.name] ?? '';
            }
            addressForm.elements.label.focus();
        });
        const remove = document.createElement('button');
        remove.textContent = 'Remove ' + entry.label;
        remove.addEventListener('click', async () => {
            if (!confirm('Remove this saved address?')) return;
            remove.disabled = true;
            try {
                await addressRequest('/' + entry.id,'DELETE');
                if (editing === entry.id) addressForm.reset();
                await refreshAddresses();
                addressStatus.textContent = 'Address removed.';
            } catch (error) {
                addressStatus.textContent = error.message;
                remove.disabled = false;
            }
        });
        section.append(title,line,edit,remove);
        addressList.append(section);
    }
}

addressForm.addEventListener('reset', () => {
    editing = undefined;
    addressTitle.textContent = 'Add an address';
});

addressForm.addEventListener('submit', async event => {
    event.preventDefault();
    const submit=event.submitter;
    submit.disabled=true;
    const data=Object.fromEntries(new FormData(addressForm));
    data.is_default=addressForm.elements.is_default.checked;
    try {
        await addressRequest(editing ? '/' + editing : '', editing ? 'PUT' : 'POST', data);
        addressForm.reset();
        await refreshAddresses();
        addressStatus.textContent='Address saved.';
    } catch (error) {
        addressStatus.textContent=error.message;
    } finally {
        submit.disabled=false;
    }
});
refreshAddresses().catch(error => { addressStatus.textContent=error.message; });
