'use strict';

const assert = require('node:assert/strict');
const { createHash, createHmac, createCipheriv, randomBytes, randomUUID } = require('node:crypto');
const { execFileSync } = require('node:child_process');
const { readFileSync } = require('node:fs');

const app = new URL(process.env.STUDIO_SMOKE_ORIGIN ?? 'http://127.0.0.1:43180');
const db = new URL(process.env.STUDIO_SMOKE_DATABASE_URL ?? 'postgres://ravan_test@127.0.0.1:55432/studio_smoke');
assert.equal(app.hostname, '127.0.0.1');
assert.equal(db.hostname, '127.0.0.1');
assert.equal(db.pathname, '/studio_smoke');
const psql = process.env.STUDIO_SMOKE_PSQL ?? 'psql';
const contourSvg='<svg xmlns="http://www.w3.org/2000/svg"><path fill-rule="evenodd" d="M0 0H20V20H0Z M5 5H15V15H5Z"/></svg>';
const logoPng='iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAAAAABX3VL4AAAADklEQVR4nGNg+M/wnwEABgAB/4/x/JoAAAAASUVORK5CYII=';

function sql(statement) {
    return execFileSync(psql, [db.href, '-X', '-t', '-A', '-q', '-v', 'ON_ERROR_STOP=1', '-c', statement], {
        encoding: 'utf8',
    }).trim();
}

function servicePricing(base_cents,minimum_cents=0) {
    return {base_cents,reason:'Verified fixture cost',policy:{
        method:'markup',rate_basis_points:0,payment_basis_points:0,payment_fixed_cents:0,
        packaging_cents:0,overhead_cents:0,minimum_cents,membership_discount:false
    }};
}

async function call(path, { method = 'GET', body, cookie, status = 200, origin = app.origin, file, revisionNote } = {}) {
    const headers = { Origin: origin };
    if (cookie) headers.Cookie = cookie;
    if (file) {
        headers['X-File-Name'] = file.name;
        headers['Content-Type'] = 'application/octet-stream';
        if (revisionNote !== undefined) headers['X-Revision-Note'] = Buffer.from(revisionNote).toString('base64');
    } else if (body !== undefined) headers['Content-Type'] = 'application/json';
    const response = await fetch(new URL(path, app), { method, headers,
        body: file?.bytes ?? (body === undefined ? undefined : JSON.stringify(body)) });
    const text = await response.text();
    assert.equal(response.status, status, method + ' ' + path + ' ' + text);
    return {
        result: text && response.headers.get('content-type')?.includes('json') ? JSON.parse(text) : text,
        headers: response.headers,
    };
}

async function partnerPdf(path, account, prefix, body) {
    const headers = { Origin: app.origin, Cookie: account.cookie };
    if (body) headers['Content-Type'] = 'application/json';
    const response = await fetch(new URL(path, app), { method: 'POST', headers, body: body && JSON.stringify(body) });
    assert.equal(response.status, 200, path + ' ' + (response.ok ? '' : await response.text()));
    assert.equal(response.headers.get('content-type'), 'application/pdf');
    assert.match(response.headers.get('cache-control'), /no-store/);
    const filename = response.headers.get('content-disposition');
    assert.match(filename, new RegExp('filename=' + prefix + '-[0-9]+\\.pdf$'));
    const bytes = Buffer.from(await response.arrayBuffer());
    assert.equal(bytes.subarray(0, 5).toString(), '%PDF-');
    return { filename, bytes };
}

async function account() {
    const email = randomUUID() + '@example.test';
    const password = 'Isolated Studio test phrase only 123';
    await call('/api/auth/register', { method: 'POST', body: { email, password, display_name: 'Local smoke customer' }, status: 202 });
    const id = sql("SELECT id FROM users WHERE email = '" + email + "'");
    assert.ok(id);
    const emailBody = sql("SELECT body FROM email_outbox WHERE recipient = '" + email + "' ORDER BY created_at DESC LIMIT 1");
    const verification = emailBody.match(/#([a-f0-9]{64})\b/)?.[1];
    assert.ok(verification);
    await call('/api/auth/verify', { method: 'POST', body: { token: verification }, status: 204 });
    const response = await call('/api/auth/login', { method: 'POST', body: { email, password } });
    const cookie = response.headers.get('set-cookie').split(';')[0];
    const me = await call('/api/auth/me', { cookie });
    assert.equal(me.result.id, id);
    return { id, cookie, email, password };
}

function staffSession() {
    const id = randomUUID();
    const token = randomUUID().replaceAll('-', '') + randomUUID().replaceAll('-', '');
    const hash = createHash('sha256').update(token).digest('hex');
    sql("INSERT INTO users(id,email,password_hash,display_name,email_verified_at) VALUES('" + id
        + "','" + id + "@example.test','unused','Fixture administrator',now());"
        + "INSERT INTO user_roles(user_id,role_id) SELECT '" + id + "',id FROM roles WHERE name='Super Admin';"
        + "INSERT INTO sessions(id,user_id,token_hash,csrf_hash,expires_at,staff_authenticated) VALUES('"
        + randomUUID() + "','" + id + "',decode('" + hash + "','hex'),'','infinity',true);");
    return { id, cookie: 'ravan_session=' + token };
}

const mesh = Buffer.from([
    'v 0 0 0','v 10 0 0','v 0 10 0','v 0 0 10','f 1 3 2','f 1 2 4','f 2 3 4','f 3 1 4',
].join('\n'));


async function chromium(customer, staff, project, partner, manufacturingOrder, operator, service, paidOrder, subscriber, deliverySources, stockItem, reliefProject, professional, designerFixture) {
    const debug = new URL(process.env.STUDIO_SMOKE_BROWSER);
    assert.equal(debug.hostname, '127.0.0.1');
    const opened=await fetch(new URL('/json/new?about:blank',debug),{method:'PUT'});
    assert.ok(opened.ok,'Could not open a fresh Chromium fixture tab');
    const target=await opened.json();
    const socket = new WebSocket(target.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => {
        socket.addEventListener('open', resolve, { once: true });
        socket.addEventListener('error', reject, { once: true });
    });
    let sequence = 0;
    const pending = new Map();
    socket.addEventListener('message', message => {
        const packet = JSON.parse(message.data);
        const resolve = pending.get(packet.id);
        if (resolve) { pending.delete(packet.id); resolve(packet); }
    });

    function cdp(method, params = {}) {
        return new Promise((resolve, reject) => {
            const id = ++sequence;
            const timer = setTimeout(() => { pending.delete(id); reject(new Error(method + ' timed out')); }, 8000);
            pending.set(id, packet => {
                clearTimeout(timer);
                if (packet.error) reject(new Error(packet.error.message));
                else resolve(packet.result);
            });
            socket.send(JSON.stringify({ id, method, params }));
        });
    }

    async function evaluate(expression) {
        const response = await cdp('Runtime.evaluate', { expression, returnByValue: true });
        assert.ok(!response.exceptionDetails,
            response.exceptionDetails?.exception?.description??response.exceptionDetails?.text);
        return response.result.value;
    }

    async function waitFor(expression) {
        for (let attempt = 0; attempt < 100; attempt++) {
            if (await evaluate(expression)) return;
            await new Promise(resolve => setTimeout(resolve, 100));
        }
        const state=await evaluate("location.pathname+' '+(document.getElementById('studio-status')?.textContent??'')");
        throw new Error('Browser condition not met: '+expression+' ('+state+')');
    }

    async function setSession(account) {
        const value = account.cookie.split('=')[1];
        const result=await cdp('Network.setCookie', { name: 'ravan_session', value, url: app.origin, path: '/', httpOnly: true });
        assert.equal(result.success,true,'Could not set the Chromium fixture session');
    }

    try {
        await cdp('Network.enable');
        await cdp('Network.setCacheDisabled',{cacheDisabled:true});
        await setSession(designerFixture.account);
        await cdp('Page.navigate',{url:app.origin+'/admin/studio/designer/'});
        await waitFor("[...document.querySelectorAll('#assignments button')].some(button=>button.textContent.includes('Fixture designer workspace'))");
        await evaluate("[...document.querySelectorAll('#assignments button')].find(button=>button.textContent.includes('Fixture designer workspace')).click()");
        await waitFor("document.querySelector('#assignment form input[type=file]')");
        await evaluate(`(()=>{
            const form=document.querySelector('#assignment form');
            const transfer=new DataTransfer();
            transfer.items.add(new File([atob('${mesh.toString('base64')}')],'designer.obj'));
            form.querySelector('input[type=file]').files=transfer.files;
            form.querySelector('textarea').value='Browser fixture revision';
            form.requestSubmit(form.querySelector('button[type=submit]'));
        })()`);
        await waitFor("document.querySelector('#assignment')?.textContent.includes('Browser fixture revision')");
        for(const [width,height,mobile] of [[1280,900,false],[820,1000,true],[390,844,true]]){
            await cdp('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile});
            await waitFor(`document.querySelector('#assignment')?.textContent.includes('Browser fixture revision') &&
                document.documentElement.scrollWidth<=${width}`);
        }
        await cdp('Emulation.clearDeviceMetricsOverride');

        await setSession(customer);
        for (const [source, query] of deliverySources.entries()) {
            if (source === 1) {
                await call('/api/cart/items/'+stockItem,{cookie:customer.cookie,method:'PUT',body:{quantity:1},status:204});
                await cdp('Emulation.setDeviceMetricsOverride', {width:390,height:844,deviceScaleFactor:1,mobile:true});
            }
            await cdp('Page.navigate', {url:app.origin+'/shop/delivery/?'+new URLSearchParams(query)});
            await waitFor("location.search.includes('"+Object.keys(query)[0]+"=') && document.querySelector('#shipping')?.options.length > 0 && !document.querySelector('#delivery').hidden");
            if (source === 1) await evaluate("document.querySelector('[name=include_cart]').click()");
            await evaluate("document.querySelector('#delivery').requestSubmit()");
            await waitFor("document.querySelector('#review button')?.textContent === 'Place delivery order'");
            if (source === 0) {
                await evaluate("[...document.querySelectorAll('#review button')].find(b=>b.textContent==='Save quotation to cart').click()");
                await waitFor("document.querySelector('#studio-status').textContent.includes('Quotation saved')");
                await cdp('Page.navigate', {url:app.origin+'/shop/?cart=1'});
                await waitFor("document.querySelector('#cart-lines').textContent.includes('Customization quotation')");
                await evaluate("document.querySelector('.saved-checkout-offer').click(); [...document.querySelectorAll('#cart-lines button')].find(b=>b.textContent==='Review combined checkout').click()");
                await waitFor("[...document.querySelectorAll('#cart-lines button')].some(b=>b.textContent==='Calculate total')");
                await evaluate("[...document.querySelectorAll('#cart-lines button')].find(b=>b.textContent==='Calculate total').click()");
                await waitFor("[...document.querySelectorAll('#cart-lines button')].some(b=>b.textContent==='Place combined order')");
                await evaluate("[...document.querySelectorAll('#cart-lines article')].find(row=>row.textContent.includes('Customization quotation')).querySelector('button').click()");
                await waitFor("!document.querySelector('#cart-lines').textContent.includes('Customization quotation')");
            }
            if (source === 1) {
                await waitFor("document.querySelector('#review').textContent.includes('Physical cart items included')");
                await waitFor('document.documentElement.scrollWidth <= 390');
                await call('/api/cart/items/'+stockItem,{cookie:customer.cookie,method:'PUT',body:{quantity:0},status:204});
            }
        }
        await cdp('Emulation.clearDeviceMetricsOverride');
        await cdp('Page.navigate',{url:app.origin+'/studio/?project='+project});
        const designPanel='[data-professional-revisions="'+professional+'"]';
        await waitFor(`document.querySelector(${JSON.stringify(designPanel)})`);
        await evaluate(`document.querySelector(${JSON.stringify(designPanel)}).open=true`);
        await waitFor(`document.querySelector(${JSON.stringify(designPanel)})?.textContent.includes('Final design complete.')`);
        for(const [width,height,mobile] of [[1280,900,false],[820,1000,true],[390,844,true]]){
            await cdp('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile});
            await evaluate(`[...document.querySelector(${JSON.stringify(designPanel)}).querySelectorAll('button')]
                .find(button=>button.textContent==='Compare with previous revision').click()`);
            await waitFor(`document.getElementById('model-status')?.textContent==='Model comparison ready.' &&
                document.querySelectorAll('#version-comparison canvas').length===2 &&
                document.documentElement.scrollWidth<=${width}`);
        }
        await cdp('Emulation.clearDeviceMetricsOverride');
        await cdp('Page.navigate',{url:app.origin+'/studio/?project='+reliefProject.project});
        await waitFor("document.getElementById('project-title')?.textContent === 'Fixture printable text'");
        await waitFor("[...document.querySelectorAll('#versions summary')].some(item=>item.textContent==='Printable text')");
        await evaluate(`(()=> {
            const row=document.querySelector('[data-printable-version="${reliefProject.version}"]').parentElement;
            [...row.querySelectorAll('button')].find(button=>button.textContent==='Preview').click();
        })()`);
        await waitFor("document.querySelector('#viewer canvas') && [...document.querySelectorAll('#version-tools summary')].some(item=>item.textContent==='Preview build plate')");
        await evaluate(`(()=>{
            const controls=document.querySelector('#version-tools');
            const click=label=>[...controls.querySelectorAll('button')].find(button=>button.textContent===label).click();
            click('Model bounds');click('Orthographic view');
            const plate=[...controls.querySelectorAll('details')].find(item=>item.querySelector('summary').textContent==='Preview build plate');
            plate.open=true;plate.querySelector('input[type=checkbox]').click();
            const appearance=[...controls.querySelectorAll('details')].find(item=>item.querySelector('summary').textContent==='Preview appearance');
            appearance.open=true;
            const finish=appearance.querySelector('select');
            finish.value='metal';finish.dispatchEvent(new Event('change',{bubbles:true}));
            click('Undo appearance');
            if(finish.value!=='')throw new Error('Preview appearance undo did not restore the original finish');
            click('Redo appearance');
            if(finish.value!=='metal')throw new Error('Preview appearance redo did not restore the edited finish');
        })()`);
        await waitFor("document.querySelector('#version-tools output:not([hidden])')?.textContent.includes('60 ? 8 ? 35 mm')");

        const manufacturingPanel='[data-manufacturing-options-version="'+reliefProject.manufacturingVersion+'"]';
        await waitFor(`document.querySelector(${JSON.stringify(manufacturingPanel)})?.textContent.includes('Fixture filament profile')`);
        await cdp('Emulation.setDeviceMetricsOverride',{width:390,height:844,deviceScaleFactor:1,mobile:true});
        await evaluate(`(()=>{
            const panel=document.querySelector('[data-printable-version="${reliefProject.version}"]');
            panel.open=true;
            panel.querySelector('input[type=text]').value='A1';
            panel.querySelector('form').requestSubmit();
        })()`);
        await waitFor("document.getElementById('model-status')?.textContent.startsWith('Printable text geometry preview') && document.querySelector('#viewer canvas')");
        await evaluate(`(()=>{
            const panel=document.querySelector('[data-printable-logo-version="${reliefProject.version}"]');
            panel.open=true;
            const transfer=new DataTransfer();
            transfer.items.add(new File([Uint8Array.from(atob('${logoPng}'),c=>c.charCodeAt(0))],'logo.png',{type:'image/png'}));
            panel.querySelector('input[type=file]').files=transfer.files;
            panel.querySelector('input[type=checkbox]').click();
            panel.querySelector('form').requestSubmit();
        })()`);
        await waitFor("document.getElementById('model-status')?.textContent.startsWith('Printable logo geometry preview') && document.querySelector('#viewer canvas')");
        await waitFor('document.documentElement.scrollWidth <= 390');
        await evaluate(`(()=>{
            const panel=document.querySelector('[data-position-version="${reliefProject.version}"]');
            panel.open=true;
            panel.querySelector('select').value='build_plate';
            panel.querySelector('form').requestSubmit();
        })()`);
        await waitFor("document.getElementById('studio-status')?.textContent==='Positioned version awaiting review.'");
        for (const [width,height,mobile] of [[1280,900,false],[820,1000,true],[390,844,true]]) {
            await cdp('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile});
            await evaluate(`(()=>{
                const panel=document.querySelector('[data-solid-edit-version="${reliefProject.version}"]');
                panel.open=true;
                const form=panel.querySelector('form');
                form.querySelector('select').value='subtract';
                const numbers=[...form.querySelectorAll('input[type=number]')];
                numbers.slice(5,8).forEach((field,index)=>{field.value=[30,4,17.5][index];});
                form.requestSubmit();
            })()`);
            await waitFor(`document.getElementById('model-status')?.textContent.startsWith('Solid edit preview') &&
                document.querySelector('#viewer canvas') &&
                [...document.querySelector('[data-solid-edit-version="${reliefProject.version}"]').querySelectorAll('button')]
                    .some(button=>button.textContent==='Save solid edit as new version' && !button.disabled) &&
                document.documentElement.scrollWidth <= ${width}`);
        }
        await evaluate(`(()=>{
            const panel=document.querySelector('[data-affine-version="${reliefProject.version}"]');
            panel.open=true;
            const form=panel.querySelector('form');
            form.querySelector('select').value='duplicate';
            form.querySelector('select').dispatchEvent(new Event('change',{bubbles:true}));
            form.requestSubmit();
        })()`);
        await waitFor("document.getElementById('model-status')?.textContent.startsWith('Model transform preview') && document.documentElement.scrollWidth <= 390");
        await evaluate("Array.from(document.querySelectorAll('#version-tools button')).find(b=>b.textContent==='Wireframe').click()");
        await waitFor("document.querySelector('#version-tools button[aria-pressed=true]')?.textContent==='Wireframe'");
        await cdp('Emulation.clearDeviceMetricsOverride');
        await evaluate(`(()=>{
            const panel=document.querySelector('[data-printable-version="${reliefProject.version}"]');
            panel.open=true;
            panel.querySelector('input[type=text]').value='A';
            const placement=[...panel.querySelectorAll('select')].find(field=>field.querySelector('option[value=surface]'));
            placement.value='surface';
            placement.dispatchEvent(new Event('change',{bubbles:true}));
            [...panel.querySelectorAll('button')].find(button=>button.textContent==='Open model to pick a surface').click();
        })()`);
        await waitFor("document.getElementById('model-status')?.textContent.startsWith('Click or tap a flat face')");
        await evaluate("Array.from(document.querySelectorAll('#version-tools button')).find(b => b.textContent === 'Top').click()");
        await evaluate("document.getElementById('viewer').scrollIntoView({block:'center',behavior:'instant'})");
        const point=await evaluate(`(()=>{
            const canvas=document.querySelector('#viewer canvas');
            const bounds=canvas.getBoundingClientRect();
            const x=bounds.left+bounds.width/2, y=bounds.top+bounds.height/2;
            return {x,y,hit:document.elementFromPoint(x,y)===canvas};
        })()`);
        assert.ok(point.hit,'The fixture surface picker must be visible at the interaction point');
        delete point.hit;
        await cdp('Input.dispatchMouseEvent',{type:'mouseMoved',buttons:0,...point});
        await cdp('Input.dispatchMouseEvent',{type:'mousePressed',button:'left',buttons:1,clickCount:1,...point});
        await cdp('Input.dispatchMouseEvent',{type:'mouseReleased',button:'left',buttons:0,clickCount:1,...point});
        await waitFor("Array.from(document.querySelectorAll('#versions [aria-live]')).some(node=>node.textContent.startsWith('Placement point'))");
        await evaluate(`document.querySelector('[data-printable-version="${reliefProject.version}"] form').requestSubmit()`);
        await waitFor("document.getElementById('model-status')?.textContent.startsWith('Printable text geometry preview')");
        if(reliefProject.font){
            await evaluate(`(()=>{
                const panel=document.querySelector('[data-printable-version="${reliefProject.version}"]');
                const font=[...panel.querySelectorAll('select')].find(field=>field.querySelector('option[value="${reliefProject.font}"]'));
                font.value='${reliefProject.font}';
                font.dispatchEvent(new Event('change',{bubbles:true}));
                panel.querySelector('textarea').value='O';
                panel.querySelector('form').requestSubmit();
            })()`);
            await waitFor(`document.getElementById('model-status')?.textContent.startsWith('Printable text geometry preview') &&
                [...document.querySelector('[data-printable-version="${reliefProject.version}"]').querySelectorAll('button')]
                  .some(button=>button.textContent==='Save printable version' && !button.disabled)`);
        }
        await evaluate(`(()=>{
            const panel=document.querySelector('[data-printable-logo-version="${reliefProject.version}"]');
            panel.open=true;
            const mode=[...panel.querySelectorAll('select')].find(field=>field.querySelector('option[value=contours]'));
            mode.value='contours';
            mode.dispatchEvent(new Event('change',{bubbles:true}));
            const file=panel.querySelector('input[type=file]');
            const transfer=new DataTransfer();
            transfer.items.add(new File([${JSON.stringify(contourSvg)}],'logo.svg',{type:'image/svg+xml'}));
            file.files=transfer.files;
            file.dispatchEvent(new Event('change',{bubbles:true}));
            panel.querySelector('input[type=checkbox]').click();
            [...panel.querySelectorAll('button')].find(button=>button.textContent==='Preview extracted contours').click();
        })()`);
        await waitFor(`Boolean(document.querySelector('[data-printable-logo-version="${reliefProject.version}"] canvas:not([hidden])'))`);
        await cdp('Page.navigate', { url: app.origin + '/studio/?project=' + project });
        await waitFor("document.getElementById('project-title')?.textContent === 'Desk tray smoke'");
        await waitFor("Array.from(document.querySelectorAll('button')).some(button => button.textContent === 'Download quotation PDF')");
        await evaluate("document.querySelector('#project-orders summary').click()");
        await waitFor("Boolean(document.querySelector('#project-order-list a[href^=\"/shop/?order=\"]'))");
        await evaluate("Array.from(document.querySelectorAll('#versions button')).find(b => b.textContent === 'Preview').click()");
        await waitFor("Boolean(document.querySelector('#viewer canvas')) && document.getElementById('model-status')?.textContent.startsWith('Visual')");
        await evaluate("Array.from(document.querySelectorAll('#version-tools button')).find(b => b.textContent === 'Orthographic view').click()");
        await evaluate("Array.from(document.querySelectorAll('#versions button')).find(b => b.textContent === 'Compare models').click()");
        await waitFor("document.querySelectorAll('#version-comparison canvas').length === 2 && document.getElementById('model-status').textContent === 'Model comparison ready.'");
        await waitFor("document.querySelector('#version-comparison table')?.textContent.includes('Boundary edges') && /From (Original fixture model|Fixture source model)/.test(document.querySelector('#versions')?.textContent)");
        await evaluate("Array.from(document.querySelectorAll('#version-tools button')).find(b => b.textContent === 'Reset both views').click()");
        await cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 1, mobile: true });
        await waitFor("document.querySelector('.comparison-viewer').getBoundingClientRect().width <= 390 && document.documentElement.scrollWidth <= 390");
        await evaluate("Array.from(document.querySelectorAll('#version-tools button')).find(b => b.textContent === 'Close comparison').click()");
        await waitFor("document.getElementById('version-comparison').hidden && document.querySelectorAll('#version-comparison canvas').length === 0");
        await evaluate("Array.from(document.querySelectorAll('#versions button')).find(b => b.textContent === 'Preview').click()");
        await waitFor("Boolean(document.querySelector('#viewer canvas')) && document.querySelector('#viewer').getBoundingClientRect().width <= 390");
        await cdp('Page.navigate', { url: app.origin + '/account/addresses/' });
        await waitFor("document.getElementById('address-list')?.textContent.includes('Smoke address')");
        await waitFor("document.documentElement.scrollWidth <= 390");
        await cdp('Page.navigate', { url: app.origin + '/studio/credits/' });
        await waitFor("document.getElementById('package')?.textContent.includes('Five test generations')");
        await waitFor("document.documentElement.scrollWidth <= 390");
        await cdp('Page.navigate', { url: app.origin + '/studio/digital/' });
        await waitFor("document.getElementById('downloads')?.textContent.includes('Access suspended')");
        await waitFor("document.documentElement.scrollWidth <= 390");
        await cdp('Page.navigate', { url: app.origin + '/account/membership/' });
        await waitFor("document.getElementById('benefits')?.textContent.includes('Fixture member')");
        await cdp('Page.navigate', { url:app.origin+'/account/notifications/' });
        await waitFor("document.getElementById('notification-list')?.textContent.includes('Fixture payment notice.')");
        await waitFor("document.documentElement.scrollWidth <= 390");
        await cdp('Page.navigate', { url: app.origin + '/shop/?order=' + paidOrder });
        await waitFor("document.getElementById('orders')?.textContent.includes('Download invoice PDF')");
        await waitFor("document.getElementById('orders')?.textContent.includes('Download refund PDF') && document.documentElement.scrollWidth <= 390");
        if (process.env.RAVAN_STRIPE_WEBHOOK_SECRET) {
            await setSession(subscriber);
            await cdp('Page.navigate', { url: app.origin + '/account/membership/' });
            await waitFor("!document.getElementById('billing-history')?.hidden && document.getElementById('membership-invoices')?.textContent.includes('Refunded')");
            await waitFor("document.documentElement.scrollWidth <= 390");
        }
        await setSession(staff);
        await cdp('Emulation.clearDeviceMetricsOverride');
        await cdp('Page.navigate', { url: app.origin + '/admin/commerce/documents/' });
        await waitFor("document.querySelector('input[name=invoice_prefix]')?.value === 'INV'");
        await waitFor("document.querySelector('input[name=quotation_prefix]')?.value === 'QUO'");
        await cdp('Page.navigate', { url: app.origin + '/admin/commerce/financial-activity/' });
        await waitFor("document.getElementById('studio-status')?.textContent === 'Page 1'");
        await evaluate("(()=>{const form=document.getElementById('expense-order');form.elements.order.value="+JSON.stringify(paidOrder)+";form.requestSubmit();})()");
        await waitFor("document.getElementById('expense-ledger')?.textContent.includes('Actual contribution incomplete.')");
        await evaluate("document.getElementById('aging-filters').requestSubmit()");
        await waitFor("document.getElementById('studio-status')?.textContent.startsWith('Aging balances loaded.')");
        await cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 1, mobile: true });
        await waitFor("document.documentElement.scrollWidth <= 390");
        await cdp('Emulation.clearDeviceMetricsOverride');
        await cdp('Page.navigate', { url: app.origin + '/admin/commerce/memberships/' });
        await waitFor("document.getElementById('tier')?.textContent.includes('Fixture member')");
        await cdp('Page.navigate', { url: app.origin + '/admin/commerce/promotions/' });
        await waitFor("document.getElementById('rule')?.textContent.includes('BONUS-')");
        await cdp('Page.navigate', { url: app.origin + '/admin/commerce/partners/' });
        await waitFor("Array.from(document.getElementById('partner')?.options??[]).some(option=>option.value==="+JSON.stringify(partner)+")");
        await evaluate("(()=>{ const field=document.getElementById('partner'); field.value="+JSON.stringify(partner)+"; field.dispatchEvent(new Event('change')); })()");
        await waitFor("document.getElementById('offer')?.textContent.includes('FDM')");
        await cdp('Page.navigate', { url: app.origin + '/admin/commerce/manufacturing/?order=' + manufacturingOrder });
        await waitFor("document.getElementById('work')?.textContent.includes('Estimated partner charge')");
        await waitFor("document.getElementById('work')?.textContent.includes('2 allocated')");
        await cdp('Page.navigate', { url: app.origin + '/admin/studio/' });
        await waitFor("Array.from(document.querySelectorAll('#queue button')).some(b => b.textContent === 'Desk tray smoke')");
        await evaluate("document.getElementById('configuration').open = true");
        await waitFor("document.getElementById('provider-forms')?.textContent.includes('OpenAI')");
        await waitFor("!!document.querySelector('#settings input[name=assistant_language]')");
        await cdp('Page.navigate',{url:app.origin+'/admin/commerce/partner-quotes/?service='+service});
        await waitFor("document.getElementById('requests')?.textContent.includes('Approved partner cost')");
        await cdp('Page.navigate',{url:app.origin+'/admin/commerce/manufacturing/'});
        await waitFor("document.getElementById('queue-work')?.textContent.includes('Ready for handoff')");
        await cdp('Emulation.setDeviceMetricsOverride',{width:390,height:844,deviceScaleFactor:1,mobile:true});
        await waitFor("document.documentElement.scrollWidth<=390");
        await cdp('Emulation.clearDeviceMetricsOverride');
        if(operator){
            await setSession(operator);
            await cdp('Emulation.setDeviceMetricsOverride',{width:390,height:844,deviceScaleFactor:1,mobile:true});
            await cdp('Page.navigate',{url:app.origin+'/manufacturing/partner/'});
            await waitFor("Array.from(document.querySelectorAll('#assignments button')).some(button=>button.textContent==='Download approved GLB')");
            await evaluate("Array.from(document.querySelectorAll('#assignments summary')).find(item=>item.textContent==='Quality inspections').click()");
            await waitFor("document.querySelector('#assignments details[open]')?.textContent.includes('Scoped quality finding')");
            await evaluate("Array.from(document.querySelectorAll('#assignments summary')).find(item=>item.textContent==='Partner invoices').click()");
            await waitFor("Array.from(document.querySelectorAll('#assignments details[open]')).some(panel=>panel.textContent.includes('Fixture invoice'))");
            await evaluate("Array.from(document.querySelectorAll('#assignments summary')).find(item=>item.textContent.startsWith('Messages')).click()");
            await waitFor("Array.from(document.querySelectorAll('#assignments details[open]')).some(panel=>panel.textContent.includes('The fixture schedule is confirmed.'))");
            await waitFor("document.documentElement.scrollWidth<=390");
        }
        console.log('Studio browser smoke passed for desktop preview, mobile layout and the administrator console.');
    } finally {
        socket.close();
        await fetch(new URL('/json/close/'+target.id,debug));
    }
}


async function membershipSmoke(customer, stranger, staff, product) {
    const tiers='/api/admin/membership/tiers', assignments='/api/admin/membership/assignments';
    const status='/api/account/membership';
    const member={id:randomUUID(),name:'Fixture member',enabled:true,priority:0,spend_floor_cents:null,
        discount_basis_points:1000,monthly_credits:4};
    const spending={...member,id:randomUUID(),name:'Fixture spending tier',priority:1,
        spend_floor_cents:1,monthly_credits:0,discount_basis_points:500};
    await call(tiers,{cookie:customer.cookie,status:401});
    await call(tiers,{cookie:staff.cookie,method:'POST',body:member,status:204});
    await call(tiers,{cookie:staff.cookie,method:'POST',body:spending,status:204});
    assert.equal((await call(status,{cookie:customer.cookie})).result.source,'spending');
    assert.equal((await call(status,{cookie:stranger.cookie})).result,null);
    const assign=tier_id=>call(assignments,{cookie:staff.cookie,method:'POST',status:204,
        body:{user_id:customer.id,tier_id}});
    const before=(await call('/api/studio',{cookie:customer.cookie})).result.granted;
    await assign(member.id);
    assert.equal((await call(status,{cookie:customer.cookie})).result.source,'manual');
    const reads=await Promise.all(Array.from({length:4},()=>call('/api/studio',{cookie:customer.cookie})));
    assert.ok(reads.every(read=>read.result.granted===before+4));
    assert.equal(sql("SELECT count(*) FROM membership_monthly_grants WHERE user_id='"+customer.id+"'"),'1');
    await call('/api/cart/items/'+product,{cookie:customer.cookie,method:'PUT',status:204,body:{quantity:1}});
    const cart=(await call('/api/cart',{cookie:customer.cookie})).result;
    assert.equal(cart.items.find(item=>item.product_id===product).unit_cents,2070);
    const review=(await call('/api/checkout/collection',{cookie:customer.cookie})).result;
    assert.equal(review.subtotal_cents,2070);
    await assign(null);
    assert.equal((await call(status,{cookie:customer.cookie})).result.source,'spending');
    await assign(member.id);
    assert.equal((await call('/api/studio',{cookie:customer.cookie})).result.granted,before+4);
    await call(tiers,{cookie:staff.cookie,method:'POST',body:{...spending,enabled:false},status:204});
}

async function partnerSmoke(customer, staff) {
    const root='/api/admin/manufacturing/partners';
    const company={id:randomUUID(),company:'Fixture printing partner '+randomUUID(),contact:'Partner operator',
        email:'planning@example.test',phone:'',enabled:true,priority:25,payment_terms_days:30,
        quality_standard:'Record dimensions before packing',availability_note:''};
    const other={...company,id:randomUUID(),company:'Other fixture supplier',enabled:false};
    const put=(path,body,status=204)=>call(path,{cookie:staff.cookie,method:'POST',body,status});
    await call(root,{cookie:customer.cookie,status:401});
    await put(root,company);
    await put(root,other);
    const base=root+'/'+company.id;
    const location={id:randomUUID(),label:'Fixture Ontario shop',address:'100 Fixture St, Toronto',
        regions:['QC','ON','ON'],enabled:true,ships_to_ravan:true,ships_direct:true,allows_collection:false,shipping_note:''};
    await put(base+'/locations',{...location,regions:['invalid']},400);
    await put(base+'/locations',location);
    await put(root+'/'+other.id+'/locations',location,404);
    const offer={id:randomUUID(),location_id:location.id,technology:'FDM',material:'PLA',color:'Blue',finish:'Matte',
        width_mm:200,depth_mm:220,height_mm:180,unit_cents:1200,setup_cents:450,shipping_cents:990,
        min_quantity:2,turnaround_days:4,restrictions:'Requires neutral packaging',enabled:true};
    await put(base+'/offers',{...offer,width_mm:0},400);
    await put(root+'/'+other.id+'/offers',offer,404);
    await put(base+'/offers',offer);
    await put(base+'/performance',{category:'quality',note:'Fixture inspection observation'});
    await call(base,{cookie:customer.cookie,status:401});
    const detail=(await call(base,{cookie:staff.cookie})).result;
    assert.equal(detail.partner.email,company.email);
    assert.equal(detail.partner.updated_by,undefined);
    assert.deepEqual(detail.locations[0].regions,['ON','QC']);
    assert.equal(detail.offers[0].unit_cents,1200);
    assert.equal(detail.performance[0].actor,undefined);
    assert.equal(detail.performance[0].note,'Fixture inspection observation');
    assert.equal((await call(root+'/'+other.id,{cookie:staff.cookie})).result.offers.length,0);
    console.log('Partner directory smoke passed for private configuration, locations, offers and scoped updates.');
    return {partner:company.id,offer:offer.id,otherPartner:other.id};
}

async function partnerQuoteSmoke(customer,staff,partner,other,offer,service,version){
    const admin='/api/admin/manufacturing';
    const partnerRoot='/api/manufacturing/partner/quotes';
    const servicePath=admin+'/services/'+service+'/quotes';
    const send=(path,body,status=204)=>call(path,{cookie:staff.cookie,method:'POST',body,status});
    const alpha=await account(), beta=await account();
    const alphaDirectory=(await call(admin+'/partners/'+partner,{cookie:staff.cookie})).result;
    const betaDirectory=(await call(admin+'/partners/'+other,{cookie:staff.cookie})).result;
    const betaLocation=randomUUID(), betaOffer=randomUUID();
    await send(admin+'/partners',{...betaDirectory.partner,enabled:true});
    await send(admin+'/partners/'+other+'/locations',{...alphaDirectory.locations[0],id:betaLocation});
    await send(admin+'/partners/'+other+'/offers',{...alphaDirectory.offers[0],id:betaOffer,location_id:betaLocation});
    await send(admin+'/partners/'+partner+'/accounts',{email:alpha.email,enabled:true});
    await send(admin+'/partners/'+other+'/accounts',{email:beta.email,enabled:true});
    const spec={technology:'FDM',material:'PLA',color:'Blue',finish:'Matte',width_mm:100,depth_mm:80,height_mm:100,
        quantity:2,province:'ON',destination:'ravan',instructions:'Quote fixture model'};
    await call(partnerRoot,{cookie:customer.cookie,status:403});
    await call(servicePath,{cookie:alpha.cookie,status:401});
    const match=await send(admin+'/quote-candidates',spec,200);
    assert.ok(match.result.some(candidate=>candidate.id===offer));
    assert.ok(match.result.some(candidate=>candidate.id===betaOffer));
    const setup={version,specification:spec,offers:[offer,betaOffer],share_model:true,validity_days:10};
    await send(servicePath,{...setup,specification:{...spec,height_mm:2000}},409);
    const created=(await send(servicePath,setup,200)).result.id;
    const initialPolicy=(await call(admin+'/selection-policy',{cookie:staff.cookie})).result;
    await send(admin+'/selection-policy',{...initialPolicy,mode:'automatic',manufacturing_weight:100,
        shipping_weight:0,time_weight:0,quality_weight:0,reliability_weight:0,priority_weight:0});
    await send(servicePath,setup,409);
    async function own(account){
        const invitations=(await call(partnerRoot,{cookie:account.cookie})).result;
        assert.equal(invitations.length,1);
        return invitations[0];
    }
    const a=(await own(alpha)).id, b=(await own(beta)).id;
    const path=id=>partnerRoot+'/'+id;
    await call(path(a)+'/file',{cookie:beta.cookie,method:'POST',status:404});
    const file=await call(path(a)+'/file',{cookie:alpha.cookie,method:'POST'});
    assert.ok(file.result.startsWith('glTF'));
    const stl=await call(path(a)+'/file?format=stl',{cookie:alpha.cookie,method:'POST'});
    assert.equal(stl.headers.get('content-type'),'model/stl');
    await call(path(a)+'/file?format=stl',{cookie:beta.cookie,method:'POST',status:404});
    await call(path(a)+'/messages',{cookie:alpha.cookie,method:'POST',status:204,body:{body:'Alpha-only clarification'}});
    await send(admin+'/invitations/'+a+'/messages',{body:'Alpha-only answer'});
    assert.deepEqual((await own(beta)).messages,[]);
    const terms={unit_cents:650,setup_cents:321,shipping_cents:240,weight_g:52,print_minutes:77,
        completes_at:new Date(Date.now()+86400000*10).toISOString(),
        expires_at:new Date(Date.now()+86400000*5).toISOString(),restrictions:'Fixture restrictions'};
    const first=randomUUID(), second=randomUUID(), third=randomUUID(), competing=randomUUID();
    const respond=(account,id,key,data,status=204)=>call(path(id)+'/respond',{
        cookie:account.cookie,method:'POST',status,body:{key,terms:data},
    });
    await respond(beta,a,first,terms,404);
    await respond(alpha,a,first,terms);
    await respond(alpha,a,first,terms);
    await respond(alpha,a,first,{...terms,setup_cents:500},409);
    await respond(alpha,a,second,{...terms,unit_cents:700});
    await send(admin+'/invitations/'+a+'/quotes/'+second+'/reject');
    await send(admin+'/invitations/'+a+'/approve',{response:second},409);
    await respond(alpha,a,third,{...terms,unit_cents:640});
    await respond(beta,b,competing,{...terms,setup_cents:0});
    await send(admin+'/invitations/'+a+'/approve',{response:first},409);
    assert.equal((await own(beta)).quotes.length,1);
    const automaticallyRecorded=(await call(servicePath,{cookie:staff.cookie})).result[0].recommendation;
    assert.equal(automaticallyRecorded.response,competing);
    const ranked=(await send(admin+'/quotes/'+created+'/recommend',undefined,200)).result.ranking;
    assert.equal(ranked[0].response,competing);
    assert.equal(ranked[1].response,third);
    await send(admin+'/invitations/'+a+'/approve',{response:third},409);
    const override={response:third,override_reason:'Fixture operator verified earlier packing slot'};
    await Promise.all([send(admin+'/invitations/'+a+'/approve',override),
        send(admin+'/invitations/'+a+'/approve',override)]);
    await send(admin+'/invitations/'+b+'/approve',{response:competing},409);
    assert.equal((await own(beta)).state,'closed');
    assert.equal((await own(alpha)).state,'approved');
    await call(path(a)+'/file',{cookie:alpha.cookie,method:'POST',status:404});
    const result=(await call(servicePath,{cookie:staff.cookie})).result[0];
    assert.equal(result.id,created);
    assert.equal(result.approval.snapshot.terms.unit_cents,640);
    assert.equal(result.approval.snapshot.selection.rank,2);
    assert.equal(result.approval.snapshot.selection.recommended,competing);
    assert.equal(result.approval.snapshot.selection.override_reason,'Fixture operator verified earlier packing slot');
    await send(admin+'/selection-policy',{...initialPolicy,revision:initialPolicy.revision+1});
    assert.equal(result.approval.total_cents,1841);
    assert.equal(result.invitations.find(invitation=>invitation.id===a).quotes.length,3);
    console.log('Partner quotation smoke passed for private clarification, GLB isolation, revisions, automatic ranking and audited approval.');
    return created;
}

async function partnerRetailSmoke(staff,service,approval,offer){
    const base='/api/admin/manufacturing';
    const policyPath=base+'/retail-policy';
    const old=(await call(policyPath,{cookie:staff.cookie})).result;
    const policy={...old,method:'markup',rate_basis_points:0,payment_basis_points:0,payment_fixed_cents:0,
        packaging_cents:0,overhead_cents:0,minimum_cents:0,membership_discount:false};
    const setPolicy=row=>call(policyPath,{cookie:staff.cookie,method:'POST',status:204,body:row});
    await setPolicy(policy);
    const cost={approval,ai_cents:100,design_cents:700,customization_cents:200,extra_cents:359};
    const preview=async()=>(await call(base+'/services/'+service+'/retail-preview',{
        cookie:staff.cookie,method:'POST',body:cost,
    })).result;
    assert.equal((await preview()).amount_cents,3200);
    const quotePath='/api/admin/studio/services/'+service+'/quote';
    const issue=(expected,status=200)=>call(quotePath,{cookie:staff.cookie,method:'POST',status,
        body:{cents:0,days:10,note:'Fixture quote for two units.',partner_price:{...cost,expected_cents:expected}}});
    await setPolicy({...policy,revision:policy.revision+1,packaging_cents:50});
    assert.equal((await preview()).amount_cents,3250);
    await issue(3200,409);
    await setPolicy({...policy,revision:policy.revision+2,rate_basis_points:1000});
    const quote=(await issue(3520)).result;
    const frozen=sql("SELECT snapshot#>>'{partner_quote,total_cents}' FROM studio_manufacturing_prices WHERE quote_id='"+quote.id+"'");
    assert.equal(frozen,'1841');
    sql("UPDATE manufacturing_partner_offers SET unit_cents=unit_cents+500 WHERE id='"+offer+"'");
    assert.equal(sql("SELECT amount_cents FROM studio_quotes WHERE id='"+quote.id+"'"),'3520');
    console.log('Partner retail pricing smoke passed for exact costs, stale pricing rejection and frozen quote terms.');
    return quote;
}

async function portalSmoke(customer,operator,staff,partner,other,order,project,file,approvedOffer){
    const outsider=await account();
    const admin='/api/admin/manufacturing';
    const portal='/api/manufacturing/partner/assignments';
    const provision=(id,who,enabled=true,status=204)=>call(admin+'/partners/'+id+'/accounts',{
        cookie:staff.cookie,method:'POST',status,body:{email:who.email,enabled},
    });
    await call(portal,{cookie:customer.cookie,status:403});
    await call(admin+'/partners/'+partner+'/accounts',{cookie:operator.cookie,status:401});
    await provision(partner,operator);
    await provision(other,outsider);
    await provision(other,operator,true,404);
    const config=(await call(admin+'/partners/'+partner,{cookie:staff.cookie})).result;
    const specification=(await call('/api/orders/'+order,{cookie:customer.cookie})).result.items[0].specification.specification;
    const offer={...config.offers[0],id:randomUUID(),min_quantity:1,
        material:specification.material||'PLA',color:specification.color||'Blue'};
    await call(admin+'/partners/'+partner+'/offers',{cookie:staff.cookie,method:'POST',status:204,body:offer});
    const route=admin+'/orders/'+order;
    const line=(await call(route,{cookie:staff.cookie})).result.items[0].id;
    const issueBody={key:randomUUID(),destination:'ravan',instruction:'Portal fixture instruction',channel:'portal',
        share_approved_file:true};
    await call(route+'/lines/'+line,{cookie:staff.cookie,method:'POST',status:409,body:{...issueBody,offer_id:offer.id}});
    const issued=(await call(route+'/lines/'+line,{cookie:staff.cookie,method:'POST',body:{...issueBody,offer_id:approvedOffer}})).result.id;
    const frozen=(await call(route,{cookie:staff.cookie})).result.items[0].assignments[0].cost;
    assert.equal(frozen.total_cents,1841);
    const po = portal+'/'+issued+'/purchase-order';
    await call(po,{cookie:outsider.cookie,method:'POST',status:404});
    await call(po,{cookie:customer.cookie,method:'POST',status:403});
    const poDocuments = await Promise.all([partnerPdf(po,operator,'PO'),
        partnerPdf(admin+'/assignments/'+issued+'/purchase-order',staff,'PO')]);
    assert.deepEqual(poDocuments[0],poDocuments[1]);
    const poSnapshot = JSON.parse(sql("SELECT snapshot FROM commerce_documents WHERE assignment_id='"+issued+"'"));
    assert.equal(poSnapshot.terms.cost.total_cents,1841);
    assert.equal(poSnapshot.terms.instruction,'Portal fixture instruction');
    assert.equal(sql("SELECT count(*) FROM commerce_documents WHERE assignment_id='"+issued+"'"),'1');
    assert.equal((await call(portal,{cookie:outsider.cookie})).result.length,0);
    const assigned=(await call(portal,{cookie:operator.cookie})).result.find(job=>job.id===issued);
    assert.ok(assigned);
    assert.equal(assigned.download,false);
    assert.equal(assigned.cost,undefined);
    assert.equal(assigned.order_id,undefined);
    const reply=(who,status=204)=>call(portal+'/'+issued,{cookie:who.cookie,method:'POST',status,
        body:{state:'accepted',note:'Fixture received'}});
    const download=(who,status)=>call(portal+'/'+issued+'/file',{cookie:who.cookie,method:'POST',status});
    await reply(outsider,404);
    await download(operator,404);
    await reply(operator);
    await reply(operator);
    await download(outsider,404);
    await call(portal+'/'+issued+'/shipments',{cookie:outsider.cookie,status:404});
    assert.equal((await call(portal+'/'+issued+'/shipments',{cookie:operator.cookie})).result.address,null);
    await download(customer,403);
    const downloaded=await download(operator,200);
    assert.equal(downloaded.headers.get('content-type'),'model/gltf-binary');
    assert.ok(downloaded.result.startsWith('glTF'));
    const stl=await call(portal+'/'+issued+'/file?format=stl',{cookie:operator.cookie,method:'POST'});
    assert.equal(stl.headers.get('content-type'),'model/stl');
    assert.equal(stl.headers.get('content-disposition'),'attachment; filename=approved-model-mm.stl');
    await call(portal+'/'+issued+'/file?format=stl',{cookie:outsider.cookie,method:'POST',status:404});
    assert.equal(downloaded.headers.get('cache-control'),'private, no-store');
    await call('/api/studio/projects/'+project+'/files/'+file,{cookie:operator.cookie,status:404});
    await provision(partner,operator,false);
    await download(operator,403);
    await provision(partner,operator,true);
    const workflow=admin+'/workflow';
    const original=(await call(workflow,{cookie:staff.cookie})).result;
    const configured={...original,preparation:true,post_processing:true,packaging:true,partner_progress:true,require_inspection:true};
    await call(workflow,{cookie:operator.cookie,status:401});
    await call(workflow,{cookie:staff.cookie,method:'POST',body:configured,status:204});
    try {
        await call(workflow,{cookie:staff.cookie,method:'POST',body:configured,status:409});
        const current=async()=>(await call(portal,{cookie:operator.cookie})).result.find(job=>job.id===issued);
        const advance=(who,state,revision,estimated_completion,status=204)=>call(portal+'/'+issued+'/progress',{
            cookie:who.cookie,method:'POST',status,body:{state,revision,estimated_completion,note:'Private production fixture'},
        });
        const accepted=await current();
        assert.deepEqual(accepted.next,['preparation']);
        const estimate=new Date(Date.now()+86400*1000).toISOString();
        await advance(outsider,'preparation',accepted.revision,estimate,404);
        await advance(operator,'printing',accepted.revision,estimate,409);
        await advance(operator,'preparation',accepted.revision,estimate);
        await advance(operator,'printing',accepted.revision,estimate,409);
        await advance(operator,'printing',(await current()).revision,estimate);
        await advance(operator,'post_processing',(await current()).revision,estimate);
        await advance(operator,'quality_check',(await current()).revision,estimate);
        await advance(operator,'packaging',(await current()).revision,estimate,409);
        const staffProgress=(state,note,status=204)=>call(admin+'/assignments/'+issued,{
            cookie:staff.cookie,method:'POST',status,body:{state,note},
        });
        await staffProgress('rework','',409);
        await staffProgress('rework','Rework requires a staff report',409);
        const inspections=portal+'/'+issued+'/inspections';
        const report={id:randomUUID(),decision:'rework',notes:'Scoped quality finding',weight_g:18,sample_quantity:1,production_seconds:2400};
        const record=(path,who,body,status=204)=>call(path,{cookie:who.cookie,method:'POST',status,body});
        await record(inspections,outsider,report,404);
        await record(inspections,operator,report);
        await record(inspections,operator,report);
        await record(inspections,operator,{...report,weight_g:17},409);
        await record(inspections,operator,{...report,sample_quantity:2},409);
        await record(inspections,operator,{...report,id:randomUUID(),sample_quantity:100},400);
        await record(inspections,operator,{...report,production_seconds:2401},409);
        await record(inspections,operator,{...report,id:randomUUID(),production_seconds:0},400);
        await staffProgress('rework','Partner report is advisory',409);
        const photo=inspections+'/'+report.id+'/photos/'+randomUUID();
        const picture=Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC','base64');
        const upload=(who,bytes,status)=>call(photo,{cookie:who.cookie,method:'PUT',status,file:{bytes,name:'fixture.png'}});
        await upload(outsider,picture,404);
        await upload(operator,Buffer.from('not a photograph'),422);
        await upload(operator,picture,204);
        await upload(operator,picture,204);
        await call(photo,{cookie:outsider.cookie,status:404});
        const photograph=await call(photo,{cookie:operator.cookie});
        assert.equal(photograph.headers.get('content-type'),'image/jpeg');
        assert.equal(photograph.headers.get('cache-control'),'private, no-store');
        const staffInspection=admin+'/assignments/'+issued+'/inspections';
        const reports=(await call(staffInspection,{cookie:staff.cookie})).result;
        assert.equal(reports[0].weight_g,18);
        assert.equal(reports[0].sample_quantity,1);
        assert.equal(reports[0].production_seconds,2400);
        assert.equal(reports[0].photos.length,1);
        const compared=async()=>(await call(route,{cookie:staff.cookie})).result.items[0].assignments[0].measurement_comparison;
        assert.equal((await compared()).staff_measurement,null);
        const review={id:randomUUID(),decision:'rework',notes:'Staff confirmed the defect',weight_g:18,production_seconds:2450};
        await record(staffInspection,staff,review);
        assert.equal((await compared()).staff_measurement,null);
        const measured=(await call(staffInspection,{cookie:staff.cookie})).result;
        assert.equal(measured.find(row=>row.id===review.id).production_seconds,2450);
        assert.equal(measured.find(row=>row.id===report.id).production_seconds,2400);
        await staffProgress('packaging','Unresolved quality failure',409);
        await staffProgress('rework','Surface review requested a reprint');
        await advance(operator,'printing',(await current()).revision,estimate);
        const tracked=(await call('/api/orders/'+order,{cookie:customer.cookie})).result.manufacturing;
        assert.deepEqual(tracked.map(job=>job.state),['printing']);
        assert.equal(Date.parse(tracked[0].estimated_completion),Date.parse(estimate));
        assert.deepEqual(Object.keys(tracked[0]).sort(),['estimated_completion','item','quantity','state']);
        assert.equal((await call(route,{cookie:staff.cookie})).result.items[0].assignments[0].events.at(-1).note,
            'Private production fixture');
    } finally {
        const {revision}=(await call(workflow,{cookie:staff.cookie})).result;
        await call(workflow,{cookie:staff.cookie,method:'POST',body:{...original,revision},status:204});
    }
    const submitInvoice=portal+'/'+issued+'/invoices';
    const staffInvoices=admin+'/assignments/'+issued+'/invoices';
    const invoice={id:randomUUID(),reference:'RAVAN-'+randomUUID(),note:'Fixture invoice',
        charges:{manufacturing_cents:100,setup_cents:10,shipping_cents:10,rework_cents:20,cancellation_cents:0}};
    const claim=(who,body,status=204)=>call(submitInvoice,{cookie:who.cookie,method:'POST',body,status});
    await claim(outsider,invoice,404);
    await claim(operator,invoice);
    await claim(operator,invoice);
    await claim(operator,{...invoice,id:randomUUID()},409);
    const finance=async()=>(await call(staffInvoices,{cookie:staff.cookie})).result;
    assert.equal((await finance()).estimated_cents,1841);
    const ledger=()=>call(submitInvoice,{cookie:operator.cookie});
    assert.equal((await ledger()).result.estimated_cents,null);
    const decision=staffInvoices+'/'+invoice.id+'/decision';
    const settlements=staffInvoices+'/'+invoice.id+'/settlements';
    const decide=(state,note,status=204)=>call(decision,{cookie:staff.cookie,method:'POST',status,body:{state,note}});
    const entry={id:randomUUID(),kind:'payment',reference:'fixture-wire-A',amount_cents:90,
        effective_on:new Date().toISOString().slice(0,10),note:'Fixture funds previously recorded'};
    const settle=(body,status=204)=>call(settlements,{cookie:staff.cookie,method:'POST',body,status});
    await settle(entry,409);
    await decide('disputed','Verify rework terms');
    await settle(entry,409);
    await decide('approved','Terms verified');
    const headers={Cookie:staff.cookie,Origin:app.origin,'Content-Type':'application/json'};
    const payment=body=>fetch(new URL(settlements,app),{method:'POST',headers,body:JSON.stringify(body)});
    const alternative={...entry,id:randomUUID(),reference:'fixture-wire-B'};
    const transfers=await Promise.all([payment(entry),payment(alternative)]);
    assert.deepEqual(transfers.map(response=>response.status).sort(),[204,409]);
    await settle(transfers[0].ok?entry:alternative);
    await settle({...entry,id:randomUUID(),kind:'credit',reference:'fixture-credit-A',amount_cents:30});
    await settle({...entry,id:randomUUID(),reference:'fixture-wire-C',amount_cents:20});
    await settle({...entry,id:randomUUID(),kind:'credit',reference:'fixture-credit-B',amount_cents:25});
    const settled=(await ledger()).result.invoices[0];
    assert.deepEqual([settled.total_cents,settled.payments_cents,settled.credits_cents,settled.balance_cents],[140,110,55,-25]);
    const partnerLedger=(await call('/api/manufacturing/partner/finance',{cookie:operator.cookie})).result;
    assert.deepEqual([partnerLedger.approved_expense_cents,partnerLedger.credit_balance_cents],[85,25]);
    const staffLedger=(await call(admin+'/partners/'+partner+'/finance',{cookie:staff.cookie})).result;
    assert.equal(staffLedger.payments_cents,110);
    assert.equal((await call('/api/manufacturing/partner/finance',{cookie:outsider.cookie})).result.payments_cents,0);
    assert.equal(JSON.stringify((await call('/api/orders/'+order,{cookie:customer.cookie})).result).includes(invoice.reference),false);
    console.log('Partner finance smoke passed for invoice isolation, disputes, concurrent settlements, credits and balances.');
    const targetWork=sql("SELECT a.id FROM manufacturing_assignments a JOIN manufacturing_partner_offers f ON f.id=a.offer_id "
        +"WHERE f.partner_id='"+partner+"' AND a.id<>'"+issued+"' AND a.state='completed' ORDER BY a.id LIMIT 1");
    assert.ok(targetWork);
    const targetInvoices=admin+'/assignments/'+targetWork+'/invoices';
    const target={id:randomUUID(),reference:'CREDIT-TARGET-'+randomUUID(),note:'Fixture second assignment invoice',
        charges:{manufacturing_cents:70,setup_cents:0,shipping_cents:0,rework_cents:0,cancellation_cents:0}};
    await call(targetInvoices,{cookie:staff.cookie,method:'POST',body:target,status:204});
    await call(targetInvoices+'/'+target.id+'/decision',{cookie:staff.cookie,method:'POST',status:204,
        body:{state:'approved',note:'Verified target invoice'}});
    const targetInfo=(await call(targetInvoices,{cookie:staff.cookie})).result;
    assert.equal(targetInfo.credit_sources.find(row=>row.id===invoice.id).available_cents,25);
    const creditUrl=targetInvoices+'/'+target.id+'/credit-transfers';
    const posting={id:randomUUID(),source_invoice:invoice.id,amount_cents:20,note:'Apply verified partner credit'};
    await call(creditUrl,{cookie:operator.cookie,method:'POST',status:401,body:posting});
    await call(creditUrl,{cookie:staff.cookie,method:'POST',status:404,body:{...posting,source_invoice:randomUUID()}});
    const sendCredit=body=>fetch(new URL(creditUrl,app),{method:'POST',headers,body:JSON.stringify(body)});
    const duplicate={...posting,id:randomUUID()};
    const attempts=await Promise.all([sendCredit(posting),sendCredit(duplicate)]);
    assert.deepEqual(attempts.map(response=>response.status).sort(),[204,409]);
    await call(creditUrl,{cookie:staff.cookie,method:'POST',status:204,body:attempts[0].ok?posting:duplicate});
    await call(creditUrl,{cookie:staff.cookie,method:'POST',status:409,body:{...posting,id:randomUUID(),amount_cents:6}});
    await call(creditUrl,{cookie:staff.cookie,method:'POST',status:204,body:{...posting,id:randomUUID(),amount_cents:5}});
    const sourceAfter=(await ledger()).result.invoices.find(row=>row.id===invoice.id);
    assert.deepEqual([sourceAfter.balance_cents,sourceAfter.credits_cents,sourceAfter.transferred_cents],[0,55,25]);
    const targetAfter=(await call(targetInvoices,{cookie:staff.cookie})).result.invoices.find(row=>row.id===target.id);
    assert.deepEqual([targetAfter.balance_cents,targetAfter.payments_cents,targetAfter.applied_cents],[45,0,25]);
    await call(targetInvoices+'/'+target.id+'/settlements',{cookie:staff.cookie,method:'POST',status:409,
        body:{...entry,id:randomUUID(),amount_cents:46}});
    const combined=(await call('/api/manufacturing/partner/finance',{cookie:operator.cookie})).result;
    assert.deepEqual([combined.approved_expense_cents,combined.payments_cents,combined.outstanding_cents,combined.credit_balance_cents],
        [155,110,45,0]);
    const date = new Date().toISOString().slice(0,10);
    const period = { start: date, end: date };
    const statement = '/api/manufacturing/partner/finance/statement';
    const staffStatement = admin+'/partners/'+partner+'/finance/statement';
    await call(staffStatement,{cookie:outsider.cookie,method:'POST',status:401,body:period});
    await call(statement,{cookie:customer.cookie,method:'POST',status:403,body:period});
    const statements = await Promise.all([partnerPdf(statement,operator,'STM',period),partnerPdf(staffStatement,staff,'STM',period)]);
    assert.deepEqual(statements[0],statements[1]);
    const statementLedger = company => JSON.parse(sql("SELECT snapshot->'ledger' FROM commerce_documents WHERE kind='partner_statement' AND partner_id='"+company+"'"));
    const statementSnapshot = statementLedger(partner);
    assert.deepEqual([statementSnapshot.opening,statementSnapshot.outstanding,statementSnapshot.credits,statementSnapshot.closing],[0,45,0,45]);
    assert.equal(statementSnapshot.entries.filter(row=>row.description.startsWith('Credit transferred')).reduce((sum,row)=>sum+row.amount,0),25);
    assert.equal(statementSnapshot.entries.filter(row=>row.description.startsWith('Credit applied')).reduce((sum,row)=>sum+row.amount,0),-25);
    assert.equal(statementSnapshot.entries.reduce((sum,row)=>sum+row.amount,0),45);
    await partnerPdf(statement,outsider,'STM',period);
    assert.deepEqual(statementLedger(other).entries,[]);
    assert.deepEqual(await partnerPdf(po,operator,'PO'),poDocuments[0]);
    console.log('Manufacturing PDF smoke passed for concurrent issuance, partner isolation, frozen purchase costs and statement reconciliation.');
    const activity='/api/admin/commerce/financial-activity';
    const filters=new URLSearchParams({start:date,end:date,partner,kind:'manufacturing_expense'});
    await call(activity+'?'+filters,{cookie:operator.cookie,status:401});
    const partnerReport=(await call(activity+'?'+filters,{cookie:staff.cookie})).result;
    assert.deepEqual(partnerReport.summary.map(row=>[row.currency,row.amount_micros]),[['CAD','1550000']]);
    assert.equal(partnerReport.entries.some(row=>row.date_basis.includes('transfer')),false);
    const exported=await call(activity+'.csv?'+filters,{cookie:staff.cookie});
    assert.match(exported.headers.get('content-type'),/^text\/csv/);
    assert.match(exported.result,/approval decision/);
    assert.equal(exported.result.includes('transferred'),false);
    const partnerAging = activity+'/aging?'+new URLSearchParams({side:'partner',partner});
    await call(partnerAging,{cookie:operator.cookie,status:401});
    const aged=(await call(partnerAging,{cookie:staff.cookie})).result;
    assert.deepEqual(aged.summary,[{side:'partner',bucket:'current',count:1,amount_cents:'45'}]);
    assert.deepEqual(aged.entries.map(row=>[row.reference,row.amount_cents]),[[target.reference,45]]);
    assert.equal(aged.accounts[0].amount_cents,'45');
    assert.ok(aged.entries[0].transactions.some(t => t.kind==='applied_credit'));
    assert.equal(aged.entries[0].overdue_cents,0);
    await call(partnerAging+'&first=45&second=30',{cookie:staff.cookie,status:400});
    const disputed=(await call(partnerAging+'&disputed=true',{cookie:staff.cookie})).result;
    assert.equal(disputed.entries.length,0);
    const agingExport=await call(activity+'/aging.csv?'+new URLSearchParams({side:'partner',partner}),{cookie:staff.cookie});
    assert.match(agingExport.result,/45,CAD/);
    console.log('Partner credit transfer smoke passed for cross-assignment balances, concurrent caps, replay and exact expense accounting.');
    const partnerThread=portal+'/'+issued+'/messages';
    const staffThread=admin+'/assignments/'+issued+'/messages';
    const message=(path,account,body,status=204)=>call(path,{cookie:account.cookie,method:'POST',status,body});
    const schedule={id:randomUUID(),body:'Please confirm the fixture schedule.'};
    await call(partnerThread,{cookie:outsider.cookie,status:404});
    await message(partnerThread,outsider,schedule,404);
    await message(staffThread,operator,schedule,401);
    await message(staffThread,staff,schedule);
    await message(staffThread,staff,schedule);
    await message(staffThread,staff,{...schedule,body:'A different message'},409);
    assert.equal((await call(portal,{cookie:operator.cookie})).result.find(row=>row.id===issued).unread_messages,1);
    const thread=(await call(partnerThread,{cookie:operator.cookie})).result;
    assert.deepEqual(thread.map(row=>[row.side,row.body]),[['staff',schedule.body]]);
    assert.deepEqual((await call(partnerThread+'?before='+thread[0].sequence,{cookie:operator.cookie})).result,[]);
    await message(partnerThread+'/read',outsider,{through:thread[0].sequence},404);
    await message(partnerThread+'/read',operator,{through:thread[0].sequence});
    assert.equal((await call(portal,{cookie:operator.cookie})).result.find(row=>row.id===issued).unread_messages,0);
    await message(partnerThread,operator,{id:randomUUID(),body:'The fixture schedule is confirmed.'});
    assert.equal((await call(route,{cookie:staff.cookie})).result.items[0].assignments.find(row=>row.id===issued).unread_messages,1);
    const staffView=(await call(staffThread,{cookie:staff.cookie})).result;
    assert.deepEqual(staffView.map(row=>row.side),['staff','partner']);
    await message(staffThread+'/read',staff,{through:staffView[1].sequence});
    assert.equal((await call(route,{cookie:staff.cookie})).result.items[0].assignments.find(row=>row.id===issued).unread_messages,0);
    assert.equal(JSON.stringify((await call('/api/orders/'+order,{cookie:customer.cookie})).result).includes(schedule.body),false);
    const notices='/api/manufacturing/partner/notifications';
    const partnerNotices=(await call(notices,{cookie:operator.cookie})).result;
    const messageNotice=partnerNotices.find(row=>row.body.includes('sent a message'));
    assert.ok(messageNotice);
    assert.equal((await call(notices,{cookie:outsider.cookie})).result.some(row=>row.id===messageNotice.id),false);
    await call(notices+'/'+messageNotice.id+'/read',{cookie:outsider.cookie,method:'POST',status:204});
    assert.equal((await call(notices,{cookie:operator.cookie})).result.find(row=>row.id===messageNotice.id).read_at,null);
    await call(notices+'/'+messageNotice.id+'/read',{cookie:operator.cookie,method:'POST',status:204});
    assert.ok((await call(notices,{cookie:operator.cookie})).result.find(row=>row.id===messageNotice.id).read_at);
    console.log('Partner message smoke passed for scoped threads, idempotent sends and persistent unread counters.');
    console.log('Partner portal smoke passed for scoped files, private inspection photos, quality-controlled rework and customer tracking.');
    return {operator, outsider, issued};
}

async function quotedReassignmentSmoke(customer,staff,previous,order,otherPartner){
    const admin='/api/admin/manufacturing';
    const path=admin+'/orders/'+order;
    const line=(await call(path,{cookie:staff.cookie})).result.items[0].id;
    const alternatives=(await call(admin+'/partners/'+otherPartner,{cookie:staff.cookie})).result.offers;
    const offer=alternatives.find(row=>row.enabled);
    assert.ok(offer);
    const replacement={key:randomUUID(),offer_id:offer.id,destination:'ravan',channel:'portal',
        instruction:'Replacement fixture',share_approved_file:true,replaces_assignment_id:previous.issued,
        reassignment_reason:'Original partner cannot complete this assignment'};
    const issue=body=>fetch(new URL(path+'/lines/'+line,app),{method:'POST',
        headers:{Cookie:staff.cookie,Origin:app.origin,'Content-Type':'application/json'},body:JSON.stringify(body)});
    assert.equal((await issue(replacement)).status,409);
    const paid=(await call('/api/orders/'+order,{cookie:customer.cookie})).result;
    await call(admin+'/assignments/'+previous.issued,{cookie:staff.cookie,method:'POST',status:204,
        body:{state:'cancelled',note:'Original partner confirmed cancellation'}});
    const portal='/api/manufacturing/partner/assignments/';
    await call(portal+previous.issued+'/file',{cookie:previous.operator.cookie,method:'POST',status:404});
    assert.equal((await issue({...replacement,replaces_assignment_id:null,reassignment_reason:null})).status,409);
    assert.equal((await issue({...replacement,destination:'collection'})).status,409);
    assert.equal((await issue(replacement)).status,409);
    await call(admin+'/assignments/'+previous.issued,{cookie:staff.cookie,method:'POST',status:204,
        body:{state:'cancelled',note:'Partner confirmed the failed prototypes yielded no usable units',confirm_unproduced:true}});
    const alternateKey={...replacement,key:randomUUID()};
    const responses=await Promise.all([issue(replacement),issue(alternateKey)]);
    assert.deepEqual(responses.map(response=>response.status).sort(),[200,409]);
    const winner=responses[0].ok?replacement:alternateKey;
    assert.equal((await issue(winner)).status,200);
    assert.equal((await issue({...winner,reassignment_reason:'Different authorization'})).status,409);
    const records=(await call(path,{cookie:staff.cookie})).result.items[0].assignments;
    const current=records.find(row=>row.id===winner.key);
    assert.equal(current.replaces_assignment_id,previous.issued);
    assert.equal(current.reassignment_reason,replacement.reassignment_reason);
    assert.notEqual(current.cost.total_cents,1841);
    assert.equal(records.filter(row=>!['cancelled','rejected'].includes(row.state)).length,1);
    await call(portal+winner.key+'/file',{cookie:previous.operator.cookie,method:'POST',status:404});
    await call(portal+winner.key,{cookie:previous.outsider.cookie,method:'POST',status:204,body:{state:'accepted',note:''}});
    await call(portal+winner.key+'/file',{cookie:previous.outsider.cookie,method:'POST'});
    assert.equal((await call('/api/orders/'+order,{cookie:customer.cookie})).result.total_cents,paid.total_cents);
    console.log('Quoted reassignment smoke passed for scoped files, current capabilities, concurrency and frozen retail prices.');
}

async function notificationSmoke(customer,stranger,staff,order){
    const cookie=customer.cookie;
    const templates='/api/admin/notifications/templates';
    const prefs='/api/account/notification-preferences';
    const notices='/api/account/notifications';
    await call(templates,{cookie,status:401});
    assert.equal((await call(prefs,{cookie})).result.order_email,false);
    const template=(await call(templates,{cookie:staff.cookie})).result.find(row=>row.event==='order_paid');
    const updated={...template,email_enabled:true,body:'Fixture payment notice.'};
    const configure=body=>call(templates,{cookie:staff.cookie,method:'POST',status:204,body});
    await configure(updated);
    try {
        await call(prefs,{cookie,method:'POST',status:204,body:{order_email:true,partner_email:false}});
        for(let index=0;index<2;index++){
            await call('/api/admin/orders/'+order,{cookie:staff.cookie,method:'POST',status:204,body:'confirm_payment'});
        }
        const matching=(await call(notices,{cookie})).result.filter(row=>row.order_id===order&&row.event==='order_paid');
        assert.equal(matching.length,1);
        assert.equal(matching[0].body,updated.body);
        const id=matching[0].id;
        assert.equal(sql("SELECT count(*) FROM email_outbox WHERE id='"+id+"'"),'1');
        assert.equal((await call(notices,{cookie:stranger.cookie})).result.some(row=>row.id===id),false);
        await call(notices+'/'+id+'/read',{cookie:stranger.cookie,method:'POST',status:204});
        assert.equal((await call(notices,{cookie})).result.find(row=>row.id===id).read_at,null);
        await call(notices+'/'+id+'/read',{cookie,method:'POST',status:204});
        assert.ok((await call(notices,{cookie})).result.find(row=>row.id===id).read_at);
        const metrics=(await call('/api/admin/notifications/email-status',{cookie:staff.cookie})).result;
        assert.ok(Number.isInteger(metrics.queued)&&Number.isInteger(metrics.failed));
    } finally {
        await configure(template);
    }
    console.log('Commerce notification smoke passed for payment replay, email opt-in and private read state.');
}

async function documentSmoke(customer, stranger, staff, order) {
    const settings = '/api/admin/commerce/documents/settings';
    const documents = '/api/orders/' + order + '/documents';
    const issue = { method: 'POST', body: { kind: 'invoice' } };
    await call(settings, { cookie: customer.cookie, status: 401 });
    await call(documents, { ...issue, cookie: stranger.cookie, status: 404 });
    const invoices = await Promise.all([
        call(documents, { ...issue, cookie: customer.cookie }),
        call(documents, { ...issue, cookie: customer.cookie }),
    ]);
    const id = invoices[0].result.id;
    assert.ok(id);
    assert.equal(invoices[1].result.id, id);
    const url = documents + '/' + id;
    await call(url, { cookie: stranger.cookie, status: 404 });
    const download = async (path, prefix) => {
        const response = await fetch(new URL(path, app), { headers: { Cookie: customer.cookie } });
        assert.equal(response.status, 200);
        assert.equal(response.headers.get('content-type'), 'application/pdf');
        assert.match(response.headers.get('content-disposition'),
            new RegExp('^attachment; filename=' + prefix + '-[0-9]+\\.pdf$'));
        assert.match(response.headers.get('cache-control'), /no-store/);
        const pdf = Buffer.from(await response.arrayBuffer());
        assert.equal(pdf.subarray(0, 5).toString(), '%PDF-');
        return pdf;
    };
    const { result: identity } = await call(settings, { cookie: staff.cookie });
    const original = await download(url, identity.invoice_prefix);
    const changed = { ...identity, business_name: 'Changed fixture identity' };
    await call(settings, { cookie: staff.cookie, method: 'POST', status: 204, body: changed });
    try {
        assert.deepEqual(await download(url, identity.invoice_prefix), original);
        assert.equal((await call(documents, { ...issue, cookie: customer.cookie })).result.id, id);
    } finally {
        const current = await call(settings, { cookie: staff.cookie });
        await call(settings, { cookie: staff.cookie, method: 'POST', status: 204,
            body: { ...identity, revision: current.result.revision } });
    }
    const contribution = '/api/admin/commerce/orders/' + order + '/contribution';
    const reviews = '/api/admin/commerce/orders/' + order + '/cost-reviews/';
    const staffReport = async () => (await call(contribution, { cookie: staff.cookie })).result;
    await call(contribution, { cookie: customer.cookie, status: 401 });
    assert.equal((await staffReport()).actual_contribution_cents, null);
    const review = (kind, state, status = 204) => call(reviews + kind, { cookie: staff.cookie, method: 'POST', status,
        body: {id: randomUUID(), state, note: 'Verified fixture cost state'} });
    for (const kind of ['ai','manufacturing','shipping','processing','design','other']) await review(kind, 'not_applicable');
    await review('packaging', 'confirmed_zero');
    assert.equal((await staffReport()).actual_contribution_cents, '899');
    const day = new Date().toISOString().slice(0,10);
    const profit = '/api/admin/commerce/financial-activity/profitability';
    const params = new URLSearchParams({start:day,end:day,group:'order',dimension:order});
    const profits = async () => (await call(profit+'?'+params,{cookie:staff.cookie})).result.entries[0];
    await call(profit+'?'+params,{cookie:customer.cookie,status:401});
    assert.equal((await profits()).actual_cents,'899');
    assert.equal((await profits()).actual_margin_bps,'10000');
    const csv = await call(profit+'.csv?'+params,{cookie:staff.cookie});
    assert.ok(csv.result.includes(order));
    for (const group of ['service','product','variant','customer']) {
        const filter = new URLSearchParams({start:day,end:day,group,customer:customer.id});
        await call(profit+'?'+filter,{cookie:staff.cookie});
    }
    const refundId = randomUUID();
    await call(documents, { cookie: customer.cookie, method: 'POST', status: 404,
        body: { kind: 'credit_note', refund_id: refundId } });
    await call('/api/admin/orders/' + order + '/refunds', { cookie: staff.cookie, method: 'POST', status: 204,
        body: { key: refundId, amount_cents: 50, reason: 'Isolated document fixture', manual_returned: true } });
    for (const [kind, prefix, refund_id] of [
        ['receipt', identity.receipt_prefix],
        ['credit_note', identity.credit_prefix, refundId],
        ['refund_confirmation', identity.refund_prefix, refundId],
    ]) {
        const issued = await call(documents, { cookie: customer.cookie, method: 'POST', body: { kind, refund_id } });
        await download(documents + '/' + issued.result.id, prefix);
    }
    const today = new Date().toISOString().slice(0, 10);
    const filters = new URLSearchParams({ start: today, end: today, customer: customer.id });
    const report = (await call('/api/admin/commerce/financial-activity?' + filters, { cookie: staff.cookie })).result;
    const sale = report.entries.filter(row => row.kind === 'sale' && row.reference === order);
    const refund = report.entries.find(row => row.kind === 'refund' && row.reference === refundId);
    assert.deepEqual(sale.map(row => [row.stream,row.amount_micros,row.tax_micros]), [['customized','9440000','450000']]);
    assert.deepEqual([refund.amount_micros,refund.tax_micros], ['500000',null]);
    const partial = await staffReport();
    assert.equal(partial.refund_tax_pending, true);
    assert.equal(partial.actual_contribution_cents, null);
    const expenses = '/api/admin/commerce/orders/' + order + '/expenses';
    const before = (await call(expenses, { cookie: staff.cookie })).result;
    assert.deepEqual(before.totals, {});
    const expense = { id: randomUUID(), kind: 'packaging', source_reference: 'Fixture packaging ' + randomUUID(),
        effective_on: today, amount_cents: 125, note: 'Fixture invoice line' };
    await call(expenses, { cookie: customer.cookie, method: 'POST', body: expense, status: 401 });
    const send = (path, body) => fetch(new URL(path, app), { method: 'POST',
        headers: { Origin: app.origin, Cookie: staff.cookie, 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
    const competing = { ...expense, id: randomUUID() };
    const posted = await Promise.all([send(expenses, expense), send(expenses, competing)]);
    assert.deepEqual(posted.map(response => response.status).sort(), [204,409]);
    const winner = posted[0].ok ? expense : competing;
    await call(expenses, { cookie: staff.cookie, method: 'POST', body: winner, status: 204 });
    assert.deepEqual((await call(expenses, { cookie: staff.cookie })).result.totals, { packaging: '125' });
    const allocated = await staffReport();
    assert.equal(allocated.categories.find(row=>row.cost.kind==='packaging').confirmed_cents,null);
    assert.deepEqual(allocated.allocations.map(row=>row.allocated_cents).sort((a,b)=>a-b),[42,83]);
    await review('packaging','confirmed_zero',409);
    await review('packaging','complete');
    assert.equal((await staffReport()).categories.find(row=>row.cost.kind==='packaging').confirmed_cents,125);
    const reversal = expenses + '/' + winner.id + '/reverse';
    const correction = { id: randomUUID(), effective_on: today, note: 'Fixture correction' };
    const duplicate = { ...correction, id: randomUUID() };
    const cancelled = await Promise.all([send(reversal, correction), send(reversal, duplicate)]);
    assert.deepEqual(cancelled.map(response => response.status).sort(), [204,409]);
    await call(reversal, { cookie: staff.cookie, method: 'POST', body: cancelled[0].ok ? correction : duplicate, status: 204 });
    const after = (await call(expenses, { cookie: staff.cookie })).result;
    assert.deepEqual(after.totals, {});
    assert.deepEqual(after.entries.map(row=>row.amount_cents).sort((a,b)=>a-b),[-125,125]);
    filters.set('kind','order_expense');
    const expenseReport = (await call('/api/admin/commerce/financial-activity?' + filters, { cookie: staff.cookie })).result;
    assert.deepEqual(expenseReport.summary.map(row => [row.stream,row.amount_micros,row.entries]), [['design','2005000',1],['packaging','0',2]]);
    const line_id = before.lines[0].id;
    const earmarked = { ...expense, id: randomUUID(), source_reference: 'Fixture earmarked ' + randomUUID(), amount_cents: 27, line_id };
    await call(expenses,{cookie:staff.cookie,method:'POST',body:{...earmarked,line_id:randomUUID()},status:404});
    await call(expenses,{cookie:staff.cookie,method:'POST',body:earmarked,status:204});
    assert.deepEqual((await staffReport()).allocations.filter(row=>row.allocated_cents>0),[{kind:'packaging',line_id,allocated_cents:27}]);
    console.log('Contribution smoke passed for cost states, partial refund uncertainty, and exact line allocation.');
    console.log('Order expense smoke passed for authorization, concurrent deduplication, immutable reversal and report attribution.');
    console.log('Commercial PDF smoke passed for order and refund documents, issuance races, ownership and immutable downloads.');
}

async function additionalModelFormats(customer){
    const cookie=customer.cookie;
    const project=(await call('/api/studio/projects',{cookie,method:'POST',body:{title:'Fixture model formats',method:'upload'}})).result.id;
    const route='/api/studio/projects/'+project;
    const upload=(name,bytes,status=200)=>call(route+'/files',{cookie,method:'PUT',file:{name,bytes},status});
    const buffer=Buffer.alloc(36);
    [0,0,0,1,0,0,0,1,0].forEach((value,index)=>buffer.writeFloatLE(value,index*4));
    const gltf={
        asset:{version:'2.0'},scene:0,scenes:[{nodes:[0]}],nodes:[{mesh:0}],
        meshes:[{primitives:[{attributes:{POSITION:0}}]}],
        buffers:[{byteLength:36,uri:'data:application/octet-stream;base64,'+buffer.toString('base64')}],
        bufferViews:[{buffer:0,byteLength:36}],
        accessors:[{bufferView:0,componentType:5126,count:3,type:'VEC3',min:[0,0,0],max:[1,1,0]}],
    };
    const imported=(await upload('fixture.gltf',Buffer.from(JSON.stringify(gltf)))).result;
    assert.ok((await call(route+'/files/'+imported.id,{cookie})).result.startsWith('glTF'));
    gltf.buffers[0].uri='https://example.test/external.bin';
    await upload('external.gltf',Buffer.from(JSON.stringify(gltf)),422);
    const ascii=Buffer.from(['solid fixture','facet normal 0 0 1','outer loop','vertex 0 0 0',
        'vertex 1 0 0','vertex 0 1 0','endloop','endfacet','endsolid fixture'].join('\n'));
    const stl=(await upload('fixture.stl',ascii)).result;
    assert.ok((await call(route+'/files/'+stl.id,{cookie})).result.startsWith('glTF'));
    // Stored 3MF fixture with one 1 cm triangle.
    const packageBytes=Buffer.from(
        'UEsDBBQAAAAIABm2m12JA64QlgAAANoAAAALAAAAX3JlbHMvLnJlbHNlz00KgzAQhuGrSA6QiQpdFHXVTbfFCwxxjKH5IzOC' +
        'vX1pV5Zuv8Xz8Q4PCig+J9584eaIIfGoNpFyBWC7UUTWuVA6YlhzjSisc3VQ0D7REXTGXKCeDTUNZ7OZsTqSUUF/A5/KLjrm' +
        'hYJq7suohFhUM78K/Z1Gb2vmvIq2OUK/REz7ilb26pODzrQ9mPazfzWYBvhJmd5QSwMEFAAAAAgAGbabXRmHmjDAAAAAXwEA' +
        'AA4AAAAzRC9pbnB1dC5tb2RlbHWQUY7DIAxEr4J8gDqk6s8KuEtK3MarACswUbqnXwUqNT/7MxrpeUa2TUgzrWoPaywWFpGf' +
        'L8TiFwpTuQT2OZX0kItPAa9zmGJ9TF5q5vhEnzLhOOgbDiOoGlkseIrCgYQyOJOppJo9FWfS/Zu8KJ4taHAmUFmc2SgLN3w4' +
        '2tVuYQD1avp7KJ6R/h/1lP4g/HRL5ik+17NVm26ZbWyh7WphbKnTLPYdsW/uDJ6uuVdeZ2dYKKjO+2FHxZth+6v7A1BLAQIU' +
        'ABQAAAAIABm2m12JA64QlgAAANoAAAALAAAAAAAAAAAAAACAAQAAAABfcmVscy8ucmVsc1BLAQIUABQAAAAIABm2m10Zh5ow' +
        'wAAAAF8BAAAOAAAAAAAAAAAAAACAAb8AAAAzRC9pbnB1dC5tb2RlbFBLBQYAAAAAAgACAHUAAACrAQAAAAA=','base64');
    const packaged=(await upload('fixture.3mf',packageBytes)).result;
    const points=[[0,0,0],[2,0,0],[0,2,0],[0,0,2]];
    const faces=[[0,2,1],[0,1,3],[1,2,3],[2,0,3]];
    const overlapping=Buffer.from(['solid overlap',
        ...[[0,0,0],[0.6,0.3,0.2]].flatMap(offset=>faces.flatMap(face=>[
            'facet normal 0 0 0','outer loop',...face.map(index=>
                'vertex '+points[index].map((value,axis)=>value+offset[axis]).join(' ')),
            'endloop','endfacet',
        ])), 'endsolid overlap'].join('\n'));
    const crossed=(await upload('crossed.stl',overlapping)).result;
    const model=(await call(route,{cookie})).result;
    for(const version of [imported.version,stl.version]){
        const geometry=model.versions.find(row=>row.id===version).geometry;
        assert.deepEqual(geometry.dimensions,[1,1,0]);
        assert.equal(geometry.integrity.boundary_edges,3);
        assert.equal(geometry.surface_area,0.5);
    }
    const physical=model.versions.find(row=>row.id===packaged.version).geometry;
    assert.deepEqual(physical.dimensions,[10,10,0]);
    assert.equal(physical.coordinate_units,'mm');
    const crossing=model.versions.find(row=>row.id===crossed.version).geometry;
    assert.equal(crossing.closed_edges,true);
    assert.equal(crossing.integrity.face_crossing,true);
    assert.equal(crossing.solid_volume,null);
    await call(route+'/state',{cookie,method:'PATCH',status:204,body:{state:'deleted'}});
    console.log('Model format smoke passed for embedded glTF, ASCII STL, millimetre 3MF and mesh diagnostics.');
}

async function manufacturingSmoke(customer,staff,product,offer_id){
    const collection='/api/checkout/collection';
    sql("UPDATE catalog_products SET made_to_order=true WHERE id='"+product+"'");
    await call('/api/cart/items/'+product,{cookie:customer.cookie,method:'PUT',status:204,body:{quantity:2}});
    const quote=(await call(collection,{cookie:customer.cookie})).result;
    const order=(await call(collection,{cookie:customer.cookie,method:'POST',body:{key:randomUUID(),
        offer_version:quote.offer_version,total_cents:quote.total_cents,revision:quote.revision}})).result.id;
    const root='/api/admin/manufacturing';
    const base=root+'/orders/'+order;
    const read=async()=>(await call(base,{cookie:staff.cookie})).result;
    const line=(await read()).items[0].id;
    const route=base+'/lines/'+line;
    const save=(body,status=200)=>call(route,{cookie:staff.cookie,method:'POST',body,status});
    const manual={key:randomUUID(),offer_id,destination:'ravan',instruction:'Fixture manual order'};
    const queue=async suffix=>(await call(root+'/queue'+suffix,{cookie:staff.cookie})).result.items;
    const orderStage=async suffix=>(await queue(suffix)).find(item=>item.line_id===line)?.stage;
    await call(base,{cookie:customer.cookie,status:401});
    await call(root+'/queue',{cookie:customer.cookie,status:401});
    await save(manual,409);
    assert.equal(await orderStage('?origin=catalog'),undefined);
    await call('/api/admin/orders/'+order,{cookie:staff.cookie,method:'POST',status:204,body:'confirm_payment'});
    assert.equal(await orderStage('?origin=catalog&stage=allocation'),'allocation');
    assert.equal(await orderStage('?origin=studio_model'),undefined);
    const pending= randomUUID();
    sql("INSERT INTO commerce_refunds(id,order_id,actor,amount_cents,reason,method,status) VALUES('"+pending+"','"+order+"','"+staff.id+"',10,'Queue fixture payment hold','stripe','pending')");
    assert.equal(await orderStage('?stage=held'),'held');
    assert.equal((await read()).held,true);
    await save(manual,409);
    sql("UPDATE commerce_refunds SET status='canceled' WHERE id='"+pending+"'");
    assert.equal(await orderStage('?origin=catalog&stage=allocation'),'allocation');
    await save({...manual,destination:'direct'},409);
    const headers={Cookie:staff.cookie,Origin:app.origin,'Content-Type':'application/json'};
    const submit=body=>fetch(new URL(route,app),{method:'POST',headers,body:JSON.stringify(body)});
    const parallel=await Promise.all([submit(manual),submit({...manual,key:randomUUID()})]);
    assert.deepEqual(parallel.map(r=>r.status).sort(),[200,409]);
    const issued=(await parallel.find(r=>r.ok).json()).id;
    await save({...manual,key:issued});
    const progress=(id,state,note='',status=204)=>call(root+'/assignments/'+id,{cookie:staff.cookie,method:'POST',status,body:{state,note}});
    const initial=(await read()).items[0].assignments;
    assert.equal(initial.length,1);
    assert.equal(initial[0].events.length,1);
    assert.equal(initial[0].cost.total_cents,4840);
    assert.equal(await orderStage('?stage=production'),'production');
    const customerOrder=(await call('/api/orders/'+order,{cookie:customer.cookie})).result;
    assert.equal(JSON.stringify(customerOrder).includes('Fixture manual order'),false);
    await progress(issued,'printing','',409);
    await progress(issued,'rejected','',409);
    await progress(issued,'rejected','Partner declined this fixture');
    const reassigned=(await save({...manual,key:randomUUID()})).result.id;
    for(const state of ['accepted','printing','quality_check'])await progress(reassigned,state);
    const staffPass={id:randomUUID(),decision:'pass',notes:'Staff sample independently measured',
        weight_g:20,sample_quantity:1,production_seconds:2430};
    await call(root+'/assignments/'+reassigned+'/inspections',{cookie:staff.cookie,method:'POST',body:staffPass,status:204});
    const measurement=(await read()).items[0].assignments.find(row=>row.id===reassigned).measurement_comparison.staff_measurement;
    assert.equal(measurement.inspection,staffPass.id);
    assert.equal(measurement.weight_g,20);
    assert.equal(measurement.production_seconds,2430);
    for(const state of ['ready','completed'])await progress(reassigned,state);
    assert.equal((await read()).items[0].assignments[0].state,'completed');
    await save({...manual,key:randomUUID()},409);
    assert.equal(await orderStage('?stage=ready'),'ready');
    console.log('Manufacturing queue smoke passed for paid-order gating, payment holds, stage filters and allocations.');
    return order;
}

async function splitShipmentSmoke(customer, staff, product, offer, partner, address){
    const cookie=customer.cookie;
    const admin='/api/admin/manufacturing';
    const operator=await account();
    await call(admin+'/partners/'+partner+'/accounts',{cookie:staff.cookie,method:'POST',status:204,
        body:{email:operator.email,enabled:true}});
    await call('/api/cart/items/'+product,{cookie,method:'PUT',status:204,body:{quantity:2}});
    const review=(await call('/api/checkout/delivery/quote?shipping='+address,{cookie})).result;
    const order=(await call('/api/checkout/delivery/quote',{cookie,method:'POST',
        body:{key:randomUUID(),shipping:address,quote_version:review.quote_version}})).result.id;
    await call('/api/admin/orders/'+order,{cookie:staff.cookie,method:'POST',status:204,body:'confirm_payment'});
    const line=(await call(admin+'/orders/'+order,{cookie:staff.cookie})).result.items[0].id;
    const assignment=(await call(admin+'/orders/'+order+'/lines/'+line,{cookie:staff.cookie,method:'POST',
        body:{key:randomUUID(),offer_id:offer,destination:'direct',channel:'portal',instruction:'Dispatch fixture'}})).result.id;
    const portal='/api/manufacturing/partner/assignments/'+assignment;
    const staffAssignment=admin+'/assignments/'+assignment;
    const shipments=portal+'/shipments';
    const op={cookie:operator.cookie};
    assert.equal((await call(shipments,op)).result.address,null);
    await call(shipments,{cookie,status:403});
    await call(portal,{...op,method:'POST',status:204,body:{state:'accepted',note:''}});
    const destination=(await call(shipments,op)).result.address;
    assert.equal(destination.line1,'2 Test Street');
    assert.equal(destination.notes,undefined);
    for(const state of ['printing','quality_check','ready']){
        await call(staffAssignment,{cookie:staff.cookie,method:'POST',status:204,body:{state,note:''}});
    }
    const first={id:randomUUID(),quantity:1,carrier:'Fixture freight',tracking_number:'LOCAL-1',tracking_url:'https://example.test/tracking/LOCAL-1'};
    const send=(body,status=204)=>call(shipments,{...op,method:'POST',body,status});
    await send({...first,tracking_url:'javascript:alert(1)'},400);
    await send({...first,quantity:3},409);
    await send(first);
    await send(first);
    await call(staffAssignment,{cookie:staff.cookie,method:'POST',status:409,body:{state:'cancelled',note:'Already dispatched'}});
    const headers={Cookie:operator.cookie,Origin:app.origin,'Content-Type':'application/json'};
    const compete=number=>fetch(new URL(shipments,app),{method:'POST',headers,
        body:JSON.stringify({...first,id:randomUUID(),tracking_number:number})});
    const results=await Promise.all([compete('LOCAL-2'),compete('LOCAL-3')]);
    assert.deepEqual(results.map(response=>response.status).sort(),[204,409]);
    const detail=async()=>(await call('/api/orders/'+order,{cookie})).result;
    const dispatched=await detail();
    assert.equal(dispatched.status,'paid');
    assert.deepEqual(dispatched.manufacturing.map(row=>row.state),['dispatched']);
    assert.equal(dispatched.partner_shipments.length,2);
    const packages=(await call(shipments,op)).result.shipments;
    await call(staffAssignment+'/shipments/'+first.id+'/delivered',{...op,method:'POST',status:401});
    for(const [index,parcel] of packages.entries()){
        const delivery=staffAssignment+'/shipments/'+parcel.id+'/delivered';
        await call(delivery,{cookie:staff.cookie,method:'POST',status:204});
        await call(delivery,{cookie:staff.cookie,method:'POST',status:204});
        const recorded=await detail();
        assert.equal(recorded.status,index===0?'paid':'fulfilled');
        assert.equal(recorded.partner_shipments.filter(row=>row.delivered_at).length,index+1);
    }
    await call(staffAssignment,{cookie:staff.cookie,method:'POST',status:204,body:{state:'completed',note:''}});
    console.log('Partner shipment smoke passed for private direct delivery, quantity races and fulfillment.');
}

async function multiPartnerAllocationSmoke(customer, staff, product, offer, otherPartner, address) {
    const base='/api/admin/manufacturing';
    const alternate=(await call(base+'/partners/'+otherPartner,{cookie:staff.cookie})).result.offers.find(row=>row.enabled);
    assert.ok(alternate);
    const cookie=customer.cookie;
    await call('/api/cart/items/'+product,{cookie,method:'PUT',status:204,body:{quantity:5}});
    const review=(await call('/api/checkout/delivery/quote?shipping='+address,{cookie})).result;
    const order=(await call('/api/checkout/delivery/quote',{cookie,method:'POST',
        body:{key:randomUUID(),shipping:address,quote_version:review.quote_version}})).result.id;
    const orderUrl='/api/admin/orders/'+order;
    await call(orderUrl,{cookie:staff.cookie,method:'POST',status:204,body:'confirm_payment'});
    const orderView=base+'/orders/'+order;
    const readLine=async()=>(await call(orderView,{cookie:staff.cookie})).result.items[0];
    const line=await readLine();
    const url=orderView+'/lines/'+line.id;
    const headers={Cookie:staff.cookie,Origin:app.origin,'Content-Type':'application/json'};
    const payload=(offerId,quantity)=>({key:randomUUID(),offer_id:offerId,quantity,destination:'direct',instruction:''});
    const send=body=>fetch(new URL(url,app),{method:'POST',headers,body:JSON.stringify(body)});
    const original=payload(offer,3);
    const other=payload(alternate.id,3);
    const race=await Promise.all([send(original),send(other)]);
    assert.deepEqual(race.map(response=>response.status).sort(),[200,409]);
    const primary=race[0].ok?original:other;
    const remainder=payload(race[0].ok?alternate.id:offer,5-primary.quantity);
    assert.equal((await send(remainder)).status,200);
    assert.equal((await send(remainder)).status,200);
    assert.equal((await send({...remainder,quantity:remainder.quantity+1})).status,409);
    const update=(id,state,note='',status=204)=>call(base+'/assignments/'+id,{cookie:staff.cookie,method:'POST',
        status,body:{state,note}});
    await update(remainder.key,'cancelled','Partner declined the allocation before production');
    assert.equal((await readLine()).allocated_quantity,primary.quantity);
    const replacement={...remainder,key:randomUUID(),replaces_assignment_id:remainder.key,
        reassignment_reason:'Replace the cancelled allocation'};
    assert.equal((await send({...replacement,quantity:1+remainder.quantity})).status,409);
    assert.equal((await send(replacement)).status,200);
    assert.equal((await readLine()).allocated_quantity,5);
    const orderDetails=async()=>(await call('/api/orders/'+order,{cookie})).result;
    assert.deepEqual((await orderDetails()).manufacturing.map(row=>row.quantity).sort(),[primary.quantity,remainder.quantity].sort());
    for(const [index,allocation] of [primary,replacement].entries()){
        for(const state of ['accepted','printing','quality_check','ready'])await update(allocation.key,state);
        const path=base+'/assignments/'+allocation.key+'/shipments';
        const parcel={id:randomUUID(),quantity:allocation.quantity,carrier:'Fixture carrier',tracking_number:'SPLIT-'+index};
        await call(path,{cookie:staff.cookie,method:'POST',status:409,body:{...parcel,quantity:allocation.quantity+1}});
        await call(path,{cookie:staff.cookie,method:'POST',status:204,body:parcel});
        await call(path+'/'+parcel.id+'/delivered',{cookie:staff.cookie,method:'POST',status:204});
        const details=await orderDetails();
        assert.equal(details.status,index===0?'paid':'fulfilled');
        assert.equal(details.manufacturing_totals[0].delivered_quantity,index===0?primary.quantity:5);
        assert.equal(details.partner_shipments.length,index+1);
    }
    console.log('Multi-partner allocation smoke passed for competing allocations, cancellation, replacement and consolidated delivery.');
}

async function promotionSmoke(customer, stranger, staff, product) {
    const promotion='/api/cart/promotion', admin='/api/admin/promotions', checkout='/api/checkout/collection';
    const suffix=randomUUID().slice(0,8).toUpperCase();
    const rule={id:randomUUID(),code:'FIXED-'+suffix,enabled:true,kind:'fixed',amount:100,
        membership_stack:true,max_uses:1,max_per_customer:1,stackable:true,stacking_group:'ORDER-PRICE'};
    const save=body=>call(admin,{cookie:staff.cookie,method:'POST',status:204,body});
    const apply=(buyer,code,status=204)=>call(promotion,{cookie:buyer.cookie,method:'PUT',body:{code},status});
    const cart=(buyer,quantity)=>call('/api/cart/items/'+product,{cookie:buyer.cookie,method:'PUT',status:204,body:{quantity}});
    const review=async buyer=>(await call(checkout,{cookie:buyer.cookie})).result;
    const orderBody=quote=>({key:randomUUID(),offer_version:quote.offer_version,total_cents:quote.total_cents,revision:quote.revision});
    const place=(buyer,quote)=>fetch(new URL(checkout,app),{method:'POST',
        headers:{Cookie:buyer.cookie,Origin:app.origin,'Content-Type':'application/json'},body:JSON.stringify(orderBody(quote))});
    await call(admin,{cookie:customer.cookie,status:401});
    await save(rule);
    const extra={...rule,id:randomUUID(),code:'RACE-CREDIT-'+suffix,kind:'credits',amount:1,stacking_group:'ORDER-CREDIT'};
    await save(extra);
    sql("UPDATE catalog_products SET made_to_order=false,stock=6 WHERE id='"+product+"'");
    const secondProduct=randomUUID();
    sql("INSERT INTO catalog_products(id,category_id,name,slug,description,sku,price_cents,stock,made_to_order,published,"
        +"material,color,height_mm,width_mm,depth_mm,weight_g) SELECT '"+secondProduct+"',category_id,name,'"+secondProduct
        +"',description,'PROMO-"+secondProduct+"',price_cents,6,false,true,material,color,height_mm,width_mm,depth_mm,weight_g"
        +" FROM catalog_products WHERE id='"+product+"'");
    const buyers=[customer,stranger], products=[product,secondProduct];
    const quotes=await Promise.all(buyers.map(async (buyer,i)=>{
        await call('/api/cart/items/'+products[i],{cookie:buyer.cookie,method:'PUT',status:204,body:{quantity:3}});
        await apply(buyer,rule.code.toLowerCase()+", "+extra.code);
        const quote=await review(buyer);
        assert.equal(quote.promotion.discount_cents,100);
        assert.equal(quote.promotion.credits,1);
        assert.equal(quote.promotion.actor,undefined);
        return quote;
    }));
    const outcomes=await Promise.all(buyers.map((buyer,i)=>place(buyer,quotes[i])));
    assert.deepEqual(outcomes.map(r=>r.status).sort(),[200,409]);
    const won=outcomes.findIndex(r=>r.ok), loser=1-won;
    const order=(await outcomes[won].json()).id;
    const detail=(await call('/api/orders/'+order,{cookie:buyers[won].cookie})).result;
    assert.equal(detail.items.length,2);
    assert.equal(detail.items.reduce((sum,line)=>sum+line.unit_cents*line.quantity,0),quotes[won].subtotal_cents);
    assert.equal(sql("SELECT stock FROM catalog_products WHERE id='"+products[won]+"'"),'3');
    await call('/api/orders/'+order+'/cancel',{cookie:buyers[won].cookie,method:'POST',status:204,body:{}});
    assert.equal(sql("SELECT stock FROM catalog_products WHERE id='"+products[won]+"'"),'6');
    assert.equal((await place(buyers[loser],await review(buyers[loser]))).status,200);

    const restricted={...rule,id:randomUUID(),code:'BONUS-'+suffix,customer_id:customer.id,product_id:product,
        kind:'credits',amount:4,max_uses:null};
    await save(restricted);
    await apply(stranger,restricted.code,409);
    await cart(customer,1);
    await apply(customer,restricted.code);
    const bonusQuote=await review(customer);
    const before=(await call('/api/studio',{cookie:customer.cookie})).result.granted;
    const bonusReply=await place(customer,bonusQuote);
    assert.equal(bonusReply.status,200);
    const bonusPath='/api/admin/orders/'+(await bonusReply.json()).id;
    for(let i=0;i<2;i++)await call(bonusPath,{cookie:staff.cookie,method:'POST',status:204,body:'confirm_payment'});
    assert.equal((await call('/api/studio',{cookie:customer.cookie})).result.granted,before+4);
    await call(bonusPath+'/refunds',{cookie:staff.cookie,method:'POST',status:204,body:{key:randomUUID(),amount_cents:bonusQuote.total_cents,
        reason:'Isolated fixture promotion refund',manual_returned:true}});
    assert.equal((await call('/api/studio',{cookie:customer.cookie})).result.granted,before);

    await cart(customer,1);
    const percent={...rule,id:randomUUID(),code:'PERCENT-'+suffix,kind:'percent',amount:1000,
        membership_stack:false,max_uses:null};
    await save(percent);
    await apply(customer,percent.code);
    await call(checkout,{cookie:customer.cookie,status:409});
    await save({...percent,membership_stack:true});
    assert.equal((await review(customer)).promotion.discount_cents,207);

    const shipping={...rule,id:randomUUID(),code:'SHIP-'+suffix,kind:'free_shipping',amount:0};
    await save(shipping);
    await apply(customer,shipping.code);
    const addresses=(await call('/api/account/addresses',{cookie:customer.cookie})).result;
    const delivery=(await call('/api/checkout/delivery/quote?shipping='+addresses[0].id,{cookie:customer.cookie})).result.quote;
    assert.equal(delivery.shipping_cents,0);
    assert.equal(delivery.promotion.free_shipping,true);
    await apply(customer,null);
    console.log('Promotion smoke passed for concurrent reservations, fixed cents, restored stock, member stacking, credit refunds and free shipping.');
}

async function stackedPromotionSmoke(customer, staff, product) {
    const endpoint='/api/admin/promotions', checkout='/api/checkout/collection', selection='/api/cart/promotion';
    const suffix=randomUUID().slice(0,8);
    const cookie=customer.cookie;
    const defaults={enabled:true,max_uses:1,max_per_customer:1,membership_stack:true,
        stackable:true,refund_restores_use:true};
    const rule=(name,kind,amount,stack_priority,stacking_group)=>({
        id:randomUUID(),code:name+'-'+suffix,kind,amount,stack_priority,stacking_group,...defaults,
    });
    const percent=rule('STACKPCT','percent',1000,20,'PERCENT');
    const fixed=rule('STACKFIX','fixed',101,10,'FIXED');
    const bonusA=rule('STACKCREDITA','credits',2,0,null);
    const bonusB=rule('STACKCREDITB','credits',3,0,null);
    const save=body=>call(endpoint,{cookie:staff.cookie,method:'POST',body,status:204});
    const apply=(code,status=204)=>call(selection,{cookie,method:'PUT',body:{code},status});
    const quote=async()=>(await call(checkout,{cookie})).result;
    await call('/api/cart/items/'+product,{cookie,method:'PUT',status:204,body:{quantity:1}});
    const base=(await quote()).subtotal_cents;
    for(const item of [percent,fixed,bonusA,bonusB])await save(item);
    await apply(percent.code+','+percent.code,400);
    const entered=[fixed.code,percent.code,bonusB.code,bonusA.code].join(', ');
    await apply(entered);
    const initial=await quote();
    assert.equal(initial.subtotal_cents,base-Math.round(base/10)-101);
    assert.equal(initial.promotion.credits,5);
    assert.deepEqual(initial.promotion.entries.slice(0,2).map(row=>row.id),[percent.id,fixed.id]);
    await apply(entered.split(', ').reverse().join(','));
    assert.equal((await quote()).offer_version,initial.offer_version);
    await save({...fixed,stacking_group:'PERCENT'});
    await call(checkout,{cookie,status:409});
    await save({...fixed,stackable:false,stacking_group:null});
    await call(checkout,{cookie,status:409});
    await save({...fixed,stack_priority:30});
    const revised=await quote();
    assert.equal(revised.subtotal_cents,base-101-Math.round((base-101)/10));
    const orderBody=offer=>({key:randomUUID(),offer_version:offer.offer_version,total_cents:offer.total_cents,revision:offer.revision});
    await call(checkout,{cookie,method:'POST',body:orderBody(initial),status:409});
    const order=(await call(checkout,{cookie,method:'POST',body:orderBody(revised)})).result.id;
    const purchase='/api/admin/orders/'+order;
    const credits=async()=>(await call('/api/studio',{cookie})).result.granted;
    const before=await credits();
    const pay=()=>call(purchase,{cookie:staff.cookie,method:'POST',body:'confirm_payment',status:204});
    await Promise.all([pay(),pay()]);
    assert.equal(await credits(),before+5);
    assert.equal(sql("SELECT count(*) FROM commerce_promotion_redemptions WHERE order_id='"+order+"'"),'4');
    assert.equal(sql("SELECT count(DISTINCT grant_id) FROM commerce_promotion_redemptions WHERE order_id='"+order+"'"),'2');
    await call(purchase+'/refunds',{cookie:staff.cookie,method:'POST',status:204,body:{
        key:randomUUID(),amount_cents:revised.total_cents,reason:'Fixture stacked promotion refund',manual_returned:true,
    }});
    assert.equal(await credits(),before);
    await call('/api/cart/items/'+product,{cookie,method:'PUT',body:{quantity:1},status:204});
    await apply(entered);
    assert.equal((await quote()).promotion.entries.length,4);
    await apply(null);
    console.log('Promotion stacking smoke passed for eligibility, priority, exact prices, independent grants and refund restoration.');
}

async function assistantSettingsSmoke(customer, staff) {
    const path='/api/admin/studio/configuration';
    const read=async()=>(await call(path,{cookie:staff.cookie})).result;
    const settings=(await read()).settings;
    const save=(body,status=204)=>call(path,{cookie:staff.cookie,method:'POST',body,status});
    await save({...settings,assistant_language:'fr-CA',assistant_templates:{unknown:'Unsupported template'}},400);
    await save({...settings,assistant_language:'fr-CA',assistant_templates:{text:'Ask about material first.'},
        required_design_questions:{material:'Which material should we use?'},
        required_design_questions_by_method:{image:{width_mm:'How wide should the model be?'}},assistant_project_tokens:2400,assistant_output_tokens:700});
    try{
        const current=(await read()).settings;
        assert.equal(current.assistant_language,'fr-CA');
        assert.equal(current.assistant_project_tokens,2400);
        assert.equal(current.assistant_output_tokens,700);
        assert.deepEqual(current.assistant_templates,{text:'Ask about material first.'});
        const publicSettings=(await call('/api/studio',{cookie:customer.cookie})).result;
        assert.deepEqual(publicSettings.required_design_questions,{material:'Which material should we use?'});
        assert.deepEqual(publicSettings.required_design_questions_by_method,{image:{width_mm:'How wide should the model be?'}});
        await save({...current,required_design_questions_by_method:{invalid:{width_mm:'Invalid method'}}},400);
        const image=(await call('/api/studio/projects',{cookie:customer.cookie,method:'POST',body:{
            method:'image',title:'Fixture image consent'
        }})).result;
        const project='/api/studio/projects/'+image.id;
        await call(project,{cookie:customer.cookie,method:'PUT',status:204,body:{
            title:'Fixture image consent',revision:1,specification:{product_name:'Tray'},generation_opt_in:true
        }});
        assert.equal((await call(project,{cookie:customer.cookie})).result.generation_opt_in,true);
        assert.equal(publicSettings.assistant_templates,undefined);
    }finally{
        const {revision}=(await read()).settings;
        await save({...settings,revision});
    }
    console.log('Studio assistant settings smoke passed for staff validation and customer question visibility.');
}

async function subscriptionSmoke(customer, staff, other) {
    const secret=process.env.RAVAN_STRIPE_WEBHOOK_SECRET;
    if(!secret)return;
    const id=randomUUID(), tier=randomUUID(), suffix=id.replaceAll('-',''), price='price_'+suffix;
    const subscription='sub_'+suffix, providerCustomer='cus_'+suffix, invoice='in_'+suffix;
    const now=Math.floor(Date.now()/1000);
    const account='/api/account/membership/subscription';
    await call('/api/admin/membership/tiers',{cookie:staff.cookie,method:'POST',status:204,body:{
        id:tier,name:'Fixture subscriber',enabled:true,priority:10,monthly_credits:3,discount_basis_points:200,
        stripe_price_id:price,subscription_cents:1000,pricing:servicePricing(1000),
    }});
    await call(account+'/'+tier,{cookie:customer.cookie,method:'POST',status:503});
    const reconcile='/api/admin/membership/subscriptions/'+customer.id+'/reconcile';
    await call(reconcile,{cookie:customer.cookie,method:'POST',body:{},status:401});
    await call(reconcile,{cookie:staff.cookie,method:'POST',body:{},status:503});
    sql("INSERT INTO membership_subscriptions(id,user_id,tier_id,price_id,unit_cents,return_url,checkout_expires_at) VALUES('"
        +id+"','"+customer.id+"','"+tier+"','"+price+"',1000,'http://127.0.0.1',now()+interval '1 hour')");
    const deliver=async (type,object,status=204,created=now)=>{
        const body=JSON.stringify({id:'evt_'+randomUUID().replaceAll('-',''),type,created,livemode:false,data:{object}});
        const signature=createHmac('sha256',secret).update(now+'.'+body).digest('hex');
        const reply=await fetch(new URL('/api/payments/stripe/webhook',app),{method:'POST',body,
            headers:{'Content-Type':'application/json','Stripe-Signature':'t='+now+',v1='+signature}});
        assert.equal(reply.status,status,type+' '+await reply.text());
    };
    const state={id:subscription,customer:providerCustomer,livemode:false,status:'active',cancel_at_period_end:false,
        metadata:{ravan_membership:id}};
    await deliver('customer.subscription.created',state);
    assert.equal((await call('/api/account/membership',{cookie:customer.cookie})).result,null);
    const paid={livemode:false,id:invoice,customer:providerCustomer,currency:'cad',status:'paid',amount_paid:1130,
        parent:{subscription_details:{subscription,metadata:{ravan_membership:id}}},
        lines:{has_more:false,data:[{amount:1000,quantity:1,currency:'cad',period:{start:now-3600,end:now+86400*27},
            pricing:{price_details:{price}},parent:{subscription_item_details:{subscription,proration:false}}}]}};
    await deliver('invoice.paid',{...paid,currency:'usd'},502);
    await Promise.all([deliver('invoice.paid',paid),deliver('invoice.paid',paid)]);
    assert.equal(sql("SELECT count(*) FROM membership_subscription_invoices WHERE invoice_id='"+invoice+"'"),'1');
    assert.equal((await call('/api/account/membership',{cookie:customer.cookie})).result.source,'subscription');
    assert.equal((await call('/api/studio',{cookie:customer.cookie})).result.granted,3);
    assert.equal((await call('/api/studio',{cookie:customer.cookie})).result.granted,3);
    const renewalEnd=now+86400*57;
    await deliver('invoice.paid',{...paid,id:'in_Renewal'+suffix,lines:{has_more:false,data:[
        {...paid.lines.data[0],period:{start:now+86400*27,end:renewalEnd}},
    ]}});
    assert.equal(Date.parse((await call(account,{cookie:customer.cookie})).result.subscription.paid_through),renewalEnd*1000);
    assert.equal((await call('/api/studio',{cookie:customer.cookie})).result.granted,3);

    const annualTier=randomUUID(), annualPrice='price_Annual'+suffix, change=randomUUID();
    const changeInvoice='in_Change'+suffix, item='si_'+suffix;
    await call('/api/admin/membership/tiers',{cookie:staff.cookie,method:'POST',status:204,body:{
        id:annualTier,name:'Fixture annual',enabled:true,priority:20,monthly_credits:8,discount_basis_points:300,
        stripe_price_id:annualPrice,subscription_cents:8000,billing_interval:'year',
    }});
    await call('/api/account/membership/plan-preview/'+annualTier,{cookie:customer.cookie,method:'POST',status:503});
    sql("INSERT INTO membership_plan_changes(id,subscription_id,from_price,to_tier,to_price,to_cents,to_interval,"
        +"item_id,base_invoice,starts_at,preview_total,preview_due,status,invoice_id) VALUES('"+change+"','"+id
        +"','"+price+"','"+annualTier+"','"+annualPrice+"',8000,'year','"+item+"','"+invoice+"',to_timestamp("
        +now+"),8000,8000,'pending','"+changeInvoice+"')");
    const planInvoice={...paid,id:changeInvoice,billing_reason:'subscription_update',amount_paid:8000,
        lines:{has_more:false,data:[{...paid.lines.data[0],amount:8000,
            period:{start:now,end:now+86400*365},pricing:{price_details:{price:annualPrice}},
            parent:{subscription_item_details:{subscription,subscription_item:item,proration:false}},
        }]}};
    await deliver('invoice.payment_failed',{...planInvoice,status:'open',amount_paid:0});
    assert.equal((await call(account,{cookie:customer.cookie})).result.subscription.change.status,'payment_failed');
    assert.equal((await call('/api/account/membership',{cookie:customer.cookie})).result.id,tier);
    await deliver('invoice.paid',{...planInvoice,id:'in_Unrelated'+suffix},502);
    await Promise.all([deliver('invoice.paid',planInvoice),deliver('invoice.paid',planInvoice)]);
    assert.equal((await call('/api/account/membership',{cookie:customer.cookie})).result.id,annualTier);
    assert.equal((await call(account,{cookie:customer.cookie})).result.subscription.billing_interval,'year');
    assert.equal((await call('/api/studio',{cookie:customer.cookie})).result.granted,3);
    assert.equal(sql("SELECT count(*) FROM membership_subscription_invoices WHERE subscription_id='"+id
        +"' AND replaced_at IS NULL"),'1');
    await deliver('invoice.paid',paid);
    assert.equal((await call('/api/account/membership',{cookie:customer.cookie})).result.id,annualTier);
    await deliver('customer.subscription.updated',{...state,cancel_at_period_end:true},204,now+2);
    await deliver('customer.subscription.updated',state,204,now+1);
    assert.equal((await call(account,{cookie:customer.cookie})).result.subscription.cancel_at_period_end,true);
    await deliver('customer.subscription.deleted',{...state,status:'canceled'},204,now+3);
    await deliver('invoice.paid',paid);
    assert.equal((await call('/api/studio',{cookie:customer.cookie})).result.granted,0);
    assert.equal((await call('/api/account/membership',{cookie:customer.cookie})).result,null);
    assert.equal((await call(account,{cookie:customer.cookie})).result.subscription,null);
    const historyPath='/api/admin/membership/subscriptions/'+customer.id+'/invoices';
    await call(historyPath,{cookie:customer.cookie,status:401});
    const billing=(await call(historyPath,{cookie:staff.cookie})).result;
    assert.deepEqual(billing.filter(row=>row.invoice_id===invoice).map(row=>[row.refunded_cents,row.refunds]), [[0,[]]]);
    assert.deepEqual((await call('/api/admin/membership/subscriptions/'+randomUUID()+'/invoices',{cookie:staff.cookie})).result,[]);
    await call(historyPath+'/in_Unknown/reconcile',{method:'POST',cookie:staff.cookie,body:{},status:404});
    const paymentIntent='pi_'+suffix;
    sql("INSERT INTO membership_subscription_payments(stripe_payment_intent,invoice_id,paid_cents)"
        +" VALUES('"+paymentIntent+"','"+invoice+"',1130)");
    const partial={id:'re_'+suffix,amount:130,currency:'cad',payment_intent:paymentIntent,created:now,status:'succeeded'};
    await Promise.all([deliver('refund.created',partial),deliver('refund.updated',partial)]);
    const refunded=(await call(historyPath,{cookie:staff.cookie})).result.find(row=>row.invoice_id===invoice);
    assert.equal(refunded.paid_cents,1130);
    assert.equal(refunded.refunded_cents,130);
    assert.equal(refunded.refunds.length,1);
    const ownHistory=(await call(account,{cookie:customer.cookie})).result;
    const ownInvoice=ownHistory.invoices.find(row=>row.invoice_id===invoice);
    assert.deepEqual([ownInvoice.paid_cents,ownInvoice.refunded_cents],[1130,130]);
    const otherHistory=(await call(account,{cookie:other.cookie})).result;
    assert.equal(otherHistory.invoices.some(row=>row.invoice_id===invoice),false);
    const pdf='/api/account/membership/invoices/'+invoice+'/pdf';
    await call(pdf,{method:'POST',cookie:other.cookie,status:404});
    if(!ownHistory.invoice_downloads_available){
        await call(pdf,{method:'POST',cookie:customer.cookie,status:503});
    }
    console.log('Membership subscription smoke passed for signed paid invoices, replay, credits, cancellation and refund history.');
}

async function stripeWebhookSmoke(customer, stranger, staff, order) {
    const secret = process.env.RAVAN_STRIPE_WEBHOOK_SECRET;
    if (!secret) return;
    const payable = randomUUID();
    const session = 'cs_test_' + payable.replaceAll('-', '');
    const expire = Math.floor(Date.now() / 1000) + 3600;
    sql("UPDATE commerce_orders SET payment_method='stripe' WHERE id='" + order + "';"
        + "INSERT INTO commerce_payables(id,order_id,user_id,price_version,currency,subtotal_cents,tax_cents,total_cents,"
        + "return_url,expires_at,stripe_session,status) SELECT '" + payable
        + "',id,user_id,checkout_key,currency,subtotal_cents,tax_cents,total_cents,'http://127.0.0.1',to_timestamp("
        + expire + "),'" + session + "','open' FROM commerce_orders WHERE id='" + order + "';");
    const priceVersion = sql("SELECT checkout_key FROM commerce_orders WHERE id='" + order + "'");
    const amount = Number(sql("SELECT total_cents FROM commerce_orders WHERE id='" + order + "'"));
    const target = '/api/orders/' + order;
    await call(target, { cookie: stranger.cookie, status: 404 });
    await call(target + '/cancel', { cookie: customer.cookie, method: 'POST', status: 409, body: {} });
    await call('/api/admin/orders/' + order, { cookie: staff.cookie, method: 'POST', status: 409, body: 'confirm_payment' });
    const event = { id:'evt_' + payable.replaceAll('-', ''), type:'checkout.session.completed', livemode:false,
        data:{ object:{ id:session, mode:'payment', status:'complete', payment_status:'paid', amount_total:amount,
            currency:'cad', client_reference_id:payable,
            metadata:{payable,customer:customer.id,price_version:priceVersion},
            livemode:false,expires_at:expire,payment_intent:'pi_' + payable.replaceAll('-','') }} };
    async function deliver(payload, signingSecret, status) {
        const body = JSON.stringify(payload);
        const timestamp = Math.floor(Date.now() / 1000);
        const signature = createHmac('sha256', signingSecret).update(timestamp + '.' + body).digest('hex');
        const result = await fetch(new URL('/api/payments/stripe/webhook', app), {
            method:'POST', headers:{ 'Stripe-Signature':'t=' + timestamp + ',v1=' + signature }, body
        });
        assert.equal(result.status, status, await result.text());
    }
    await deliver(event,'invalid-fixture-signature',400);
    assert.equal((await call(target,{cookie:customer.cookie})).result.status,'awaiting_payment');
    await deliver(event,secret,204);
    await deliver(event,secret,204);
    assert.equal((await call(target,{cookie:customer.cookie})).result.status,'paid');
    const recorded = await call('/api/admin/orders/' + order + '/stripe',{cookie:staff.cookie});
    assert.equal(recorded.result.events.length,1);
    const dispute={id:'du_'+payable.replaceAll('-',''),payment_intent:event.data.object.payment_intent,
        currency:'cad',amount,reason:'general',livemode:false,status:'needs_response',evidence_details:{due_by:expire}};
    const disputeEvent={id:event.id+'_dispute',type:'charge.dispute.created',livemode:false,created:expire-120,
        data:{object:dispute}};
    await deliver(disputeEvent,'invalid-fixture-signature',400);
    await deliver(disputeEvent,secret,204);
    await deliver(disputeEvent,secret,204);
    const disputePath='/api/admin/orders/'+order+'/stripe/disputes';
    await call(disputePath,{cookie:customer.cookie,status:401});
    assert.equal((await call(disputePath,{cookie:staff.cookie})).result[0].status,'needs_response');
    assert.equal(sql("SELECT count(*) FROM commerce_fulfillment_holds WHERE order_id='"+order+"'"),'1');
    await deliver({...disputeEvent,id:event.id+'_resolved',type:'charge.dispute.closed',created:expire-60,
        data:{object:{...dispute,status:'won'}}},secret,204);
    await deliver({...disputeEvent,id:event.id+'_stale',created:expire-90},secret,204);
    assert.equal((await call(disputePath,{cookie:staff.cookie})).result[0].status,'won');
    assert.equal(sql("SELECT count(*) FROM commerce_fulfillment_holds WHERE order_id='"+order+"'"),'0');

}

async function canadianDelivery(customer,stranger,staff,product) {
    const cookie=customer.cookie;
    const admin=staff.cookie;
    const policy=(await call('/api/admin/commerce/delivery',{cookie:admin})).result.policy;
    await call('/api/admin/commerce/delivery',{cookie:admin,method:'POST',status:204,body:{
        ...policy,enabled:true,transfer_instructions:'Fixture bank transfer only',
    }});
    await call('/api/admin/commerce/delivery/zones',{cookie:admin,method:'POST',status:204,body:{
        province:'ON',postal_prefix:'M5V',enabled:true,name:'Fixture delivery',carrier:'Fixture carrier',
        base_cents:500,per_kg_cents:333,free_from_cents:null,tare_g:100,max_gross_g:1000,
        length_mm:220,width_mm:180,height_mm:160,padding_mm:10,dim_divisor:5000
    }});
    await call('/api/admin/commerce/delivery/taxes',{cookie:admin,method:'POST',status:204,body:{
        province:'ON',gst_bps:0,hst_bps:1300,pst_bps:0,qst_bps:0,
        gst_shipping:false,hst_shipping:true,pst_shipping:false,qst_shipping:false,
    }});
    const address={label:'Smoke address',recipient:'Fixture recipient',line1:'1 Test Street',city:'Toronto',
        province:'ON',postal_code:'m5v1a1',is_default:true};
    const {result:{id}}=await call('/api/account/addresses',{cookie,method:'POST',body:address});
    await call('/api/account/addresses/'+id,{cookie:stranger.cookie,method:'PUT',body:address,status:404});
    await call('/api/cart/items/'+product,{cookie,method:'PUT',body:{quantity:1},status:204});
    const {result:review}=await call('/api/checkout/delivery/quote?shipping='+id,{cookie});
    assert.equal(review.quote.shipping_address.postal_code,'M5V 1A1');
    assert.equal(review.quote.shipping_cents,923);
    assert.equal(review.quote.tax_cents,419);
    const body={key:randomUUID(),shipping:id,quote_version:review.quote_version};
    const restrictions='/api/admin/commerce/payment-restrictions';
    const rule={id:randomUUID(),method:'bank_transfer',delivery_method:'shipping',
        customer_id:customer.id,min_cents:review.quote.total_cents,max_cents:review.quote.total_cents,
        includes_digital:false,reason:'Fixture restriction'};
    await call(restrictions,{cookie,method:'POST',body:rule,status:401});
    await call(restrictions,{cookie:admin,method:'POST',body:rule,status:204});
    await call('/api/checkout/delivery/quote',{cookie,method:'POST',body,status:409});
    assert.equal((await call('/api/cart',{cookie})).result.items.length,1);
    assert.ok((await call(restrictions,{cookie:admin})).result.some(row=>row.id===rule.id));
    await call(restrictions+'/'+rule.id,{cookie:admin,method:'DELETE',status:204});
    const {result:{id:order}}=await call('/api/checkout/delivery/quote',{cookie,method:'POST',body});
    const retry=await call('/api/checkout/delivery/quote',{cookie,method:'POST',body});
    assert.equal(retry.result.id,order);
    await call('/api/account/addresses/'+id,{cookie,method:'PUT',body:{...address,line1:'2 Test Street'},status:204});
    await call('/api/orders/'+order,{cookie:stranger.cookie,status:404});
    const path='/api/admin/orders/'+order;
    const shipment={carrier:'Fixture carrier',tracking_number:'LOCAL-ORDER',tracking_url:'https://example.test/track/LOCAL-ORDER'};
    await call(path+'/shipment',{cookie:admin,method:'POST',body:shipment,status:409});
    const evidence='/api/orders/'+order+'/payment-evidence';
    const claim={id:randomUUID(),reference:'Customer fixture',photograph:logoPng};
    await call(evidence,{cookie:stranger.cookie,method:'POST',body:claim,status:404});
    await call(evidence,{cookie,method:'POST',body:claim,status:204});
    await call(evidence,{cookie,method:'POST',body:claim,status:204});
    await call(evidence,{cookie,method:'POST',body:{...claim,reference:'Changed'},status:409});
    assert.equal((await call(path+'/payment-evidence',{cookie:admin})).result.length,1);
    await call(evidence+'/'+claim.id,{cookie:stranger.cookie,status:404});
    const proof=await fetch(new URL(evidence+'/'+claim.id,app),{headers:{Cookie:cookie}});
    assert.equal(proof.status,200);
    assert.equal(proof.headers.get('cache-control'),'private, no-store');
    assert.equal(proof.headers.get('content-type'),'image/jpeg');
    assert.equal((await call('/api/orders/'+order,{cookie})).result.verified_manual_cents,0);
    const receipts=path+'/manual-receipts';
    const receipt=(entry,who=admin,status=204)=>call(receipts,{cookie:who,method:'POST',body:entry,status});
    const first={id:randomUUID(),amount_cents:1000,reference:'Fixture '+randomUUID()};
    await receipt(first,cookie,401);
    await Promise.all([receipt(first),receipt(first)]);
    await receipt({...first,id:randomUUID()},admin,409);
    const partial=(await call('/api/orders/'+order,{cookie})).result;
    assert.equal(partial.status,'awaiting_payment');
    assert.equal(partial.verified_manual_cents,1000);
    assert.equal(partial.manual_receipts,null);
    const aging='/api/admin/commerce/financial-activity/aging?side=customer&customer='+customer.id;
    const entry=(await call(aging,{cookie:admin})).result.entries.find(row=>row.order_id===order);
    assert.equal(entry.amount_cents,partial.total_cents-1000);
    assert.equal(entry.payments_cents,1000);
    await call(path,{cookie:admin,method:'POST',body:'confirm_payment',status:409});
    await call('/api/orders/'+order+'/cancel',{cookie,method:'POST',body:{},status:409});
    await call(path+'/shipment',{cookie:admin,method:'POST',body:shipment,status:409});
    const reverse=()=>call(receipts+'/'+first.id+'/reverse',{cookie:admin,method:'POST',
        body:{reason:'Fixture receipt correction'},status:204});
    await reverse();
    await reverse();
    assert.equal((await call('/api/orders/'+order,{cookie})).result.verified_manual_cents,0);
    await receipt({...first,id:randomUUID(),reference:'Fixture '+randomUUID()});
    const remainder=partial.total_cents-1000;
    await receipt({id:randomUUID(),amount_cents:remainder+1,reference:'Over '+randomUUID()},admin,409);
    const settle=()=>call(receipts,{cookie:admin,method:'POST',status:204,
        body:{id:randomUUID(),amount_cents:remainder,reference:'Balance '+randomUUID()}});
    const results=await Promise.allSettled([settle(),settle()]);
    assert.equal(results.filter(result=>result.status==='fulfilled').length,1);
    assert.match(results.find(result=>result.status==='rejected').reason.message,/outstanding balance/i);
    await call(path+'/shipment',{cookie:admin,method:'POST',body:shipment,status:204});
    await call(path+'/shipment/delivered',{cookie:admin,method:'POST',body:{},status:204});
    const delivered=await call('/api/orders/'+order,{cookie});
    assert.equal(delivered.result.status,'fulfilled');
    assert.equal(delivered.result.shipment.status,'delivered');
    assert.equal(delivered.result.delivery.shipping_address.line1,'1 Test Street');
    const customerRequests='/api/orders/'+order+'/refund-requests';
    const staffRequests=path+'/refund-requests';
    const refundRequest={id:randomUUID(),amount_cents:100,reason:'Fixture refund request'};
    await call(customerRequests,{cookie:stranger.cookie,method:'POST',body:refundRequest,status:404});
    await call(customerRequests,{cookie,method:'POST',body:refundRequest,status:204});
    await call(customerRequests,{cookie,method:'POST',body:refundRequest,status:204});
    const decision={approved_cents:80,note:'Fixture approved partial amount'};
    const execution={key:randomUUID(),request_id:refundRequest.id,amount_cents:80,reason:decision.note,manual_returned:true};
    await call(path+'/refunds',{cookie:admin,method:'POST',body:execution,status:409});
    await call(staffRequests+'/'+refundRequest.id,{cookie,method:'POST',body:decision,status:401});
    await call(staffRequests+'/'+refundRequest.id,{cookie:admin,method:'POST',body:decision,status:204});
    assert.equal((await call(customerRequests,{cookie})).result[0].refund_status,null);
    await call(path+'/refunds',{cookie:admin,method:'POST',body:{...execution,amount_cents:81},status:409});
    await call(path+'/refunds',{cookie:admin,method:'POST',body:execution,status:204});
    await call(path+'/refunds',{cookie:admin,method:'POST',body:{...execution,key:randomUUID()},status:409});
    assert.equal((await call(customerRequests,{cookie})).result[0].refund_status,'succeeded');
    console.log('Canadian delivery smoke passed for eligibility, private evidence, settlement, shipment and refund review.');
    return id;
}

async function paidCredits(customer,stranger,staff){
    const cookie=customer.cookie;
    const admin=staff.cookie;
    const id=randomUUID();
    const packages='/api/admin/studio/credit-packages';
    const data={id,name:'Five test generations',credits:5,price_cents:1000,pricing:{...servicePricing(800),override_cents:1000},expires_days:30,enabled:true,customer_id:customer.id};
    await call(packages,{cookie,method:'POST',body:data,status:401});
    await call(packages,{cookie:admin,method:'POST',body:data,status:204});
    await call(packages+'/tax',{cookie:admin,method:'POST',body:{province:'ON',basis_points:1300},status:204});
    const visible=await call('/api/studio/credit-packages',{cookie:stranger.cookie});
    assert.ok(!visible.result.some(p=>p.id===id));
    const prior=(await call('/api/studio',{cookie})).result.granted;
    const history='/api/studio/credits/history';
    const beforeHistory=(await call(history,{cookie})).result;
    const otherHistory=(await call(history,{cookie:stranger.cookie})).result;
    await call(history,{status:401});
    const billing=(await call('/api/account/addresses',{cookie})).result[0].id;
    const choices={package:id,billing};
    const quote='/api/studio/credit-packages/quote';
    const params=new URLSearchParams(choices);
    await call(quote+'?'+params,{cookie:stranger.cookie,status:404});
    const reviewed=(await call(quote+'?'+params,{cookie})).result;
    assert.equal(reviewed.quote.total_cents,1130);
    const purchase={...choices,key:randomUUID(),quote_version:reviewed.quote_version};
    const {result:{id:order}}=await call(quote,{cookie,method:'POST',body:purchase});
    assert.equal((await call(quote,{cookie,method:'POST',body:purchase})).result.id,order);
    assert.equal((await call('/api/studio',{cookie})).result.granted,prior);
    const orderPath='/api/admin/orders/'+order;
    const aging='/api/admin/commerce/financial-activity/aging?'+new URLSearchParams({side:'customer',customer:customer.id});
    await call(aging,{cookie,status:401});
    const balance=(await call(aging,{cookie:admin})).result.entries.find(row=>row.reference===order);
    assert.deepEqual([balance.amount_cents,balance.bucket,balance.due_basis],[1130,'current','payment hold expiry']);
    for(let i=0;i<2;i++) await call(orderPath,{cookie:admin,method:'POST',body:'confirm_payment',status:204});
    assert.equal((await call(aging,{cookie:admin})).result.entries.some(row=>row.reference===order),false);
    assert.equal((await call('/api/studio',{cookie})).result.granted,prior+5);
    const added=(await call(history,{cookie})).result[0];
    assert.equal((await call(history,{cookie})).result.length,beforeHistory.length+1);
    assert.deepEqual([added.action,added.units,added.free_allowance],['grant',5,false]);
    assert.deepEqual(Object.keys(added).sort(),['action','created_at','expires_at','free_allowance','operation','units']);
    const refund={key:randomUUID(),amount_cents:1130,reason:'Isolated fixture credit refund',manual_returned:true};
    for(let i=0;i<2;i++) await call(orderPath+'/refunds',{cookie:admin,method:'POST',body:refund,status:204});
    const revoked=(await call(history,{cookie})).result[0];
    assert.deepEqual([revoked.action,revoked.units],['revoked',5]);
    assert.deepEqual((await call(history,{cookie:stranger.cookie})).result,otherHistory);

    assert.equal((await call('/api/studio',{cookie})).result.granted,prior);
    const shared=randomUUID();
    await call(packages,{cookie:admin,method:'POST',body:{...data,id:shared,name:'Promotion fixture credits',customer_id:null},status:204});
    const secondBilling=(await call('/api/account/addresses',{cookie:stranger.cookie,method:'POST',body:{
        label:'Fixture billing',recipient:'Fixture buyer',line1:'3 Test Street',city:'Toronto',province:'ON',postal_code:'M5V 1A1',
    }})).result.id;
    const rule={id:randomUUID(),code:'CREDITS-'+randomUUID().slice(0,8),enabled:true,kind:'fixed',amount:125,
        scopes:['credits'],max_uses:1,max_per_customer:1,membership_stack:false,refund_restores_use:true};
    const config=body=>call('/api/admin/promotions',{cookie:admin,method:'POST',body,status:204});
    await config(rule);
    await call('/api/cart/promotion',{cookie,method:'PUT',body:{code:rule.code},status:409});
    const buyers=[customer,stranger],addresses=[billing,secondBilling];
    const paramsFor=index=>({package:shared,billing:addresses[index],promo_code:rule.code});
    const preview=index=>call(quote+'?'+new URLSearchParams(paramsFor(index)),{cookie:buyers[index].cookie});
    const redemptions=await Promise.all(buyers.map((_,index)=>preview(index)));
    assert.equal(redemptions[0].result.quote.promotion.discount_cents,125);
    assert.equal(redemptions[0].result.quote.total_cents,989);
    const proposed=redemptions.map(({result},i)=>({...paramsFor(i),key:randomUUID(),quote_version:result.quote_version}));
    const place=(i,body)=>fetch(new URL(quote,app),{method:'POST',
        headers:{Cookie:buyers[i].cookie,Origin:app.origin,'Content-Type':'application/json'},body:JSON.stringify(body)});
    const competing=await Promise.all(proposed.map((body,i)=>place(i,body)));
    assert.deepEqual(competing.map(response=>response.status).sort(),[200,409]);
    const winner=competing.findIndex(response=>response.ok), loser=1-winner;
    const discounted=(await competing[winner].json()).id;
    const detail=(await call('/api/orders/'+discounted,{cookie:buyers[winner].cookie})).result;
    assert.equal(detail.subtotal_cents,875);
    assert.equal(detail.items[0].unit_cents,875);
    await call('/api/admin/orders/'+discounted,{cookie:admin,method:'POST',body:'confirm_payment',status:204});
    await call('/api/admin/orders/'+discounted+'/refunds',{cookie:admin,method:'POST',status:204,body:{
        ...refund,key:randomUUID(),amount_cents:989,
    }});
    assert.equal((await preview(loser)).result.quote.total_cents,989);
    await config({...rule,amount:200});
    assert.equal((await place(loser,proposed[loser])).status,409);
    assert.equal((await preview(loser)).result.quote.total_cents,904);
    console.log('Credit promotion smoke passed for service eligibility, exact tax, quote freshness and refund-restored redemption.');
    console.log('Credit sale smoke passed for verified issuance, duplicate payment and refund revocation.');
}

async function quotationDocumentSmoke(quote, customer, stranger) {
    const endpoint = '/api/studio/quotes/' + quote + '/documents';
    const method = 'POST';
    await call(endpoint, { method, cookie: stranger.cookie, status: 404 });
    const issued = await Promise.all([
        call(endpoint, { method, cookie: customer.cookie }),
        call(endpoint, { method, cookie: customer.cookie }),
    ]);
    const id = issued[0].result.id;
    assert.ok(id);
    assert.equal(issued[1].result.id, id);
    await call(endpoint + '/' + id, { cookie: stranger.cookie, status: 404 });
    const response = await fetch(new URL(endpoint + '/' + id, app), { headers: { Cookie: customer.cookie } });
    assert.equal(response.status, 200);
    assert.equal(response.headers.get('content-type'), 'application/pdf');
    assert.match(response.headers.get('content-disposition'), /^attachment; filename=QUO-[0-9]+\.pdf$/);
    assert.equal(Buffer.from(await response.arrayBuffer()).subarray(0, 5).toString(), '%PDF-');
    const snapshot = JSON.parse(sql("SELECT snapshot FROM commerce_documents WHERE id='" + id + "'"));
    assert.deepEqual(Object.keys(snapshot).sort(), ['identity', 'quotation']);
    assert.equal(Object.hasOwn(snapshot.quotation, 'partner_price'), false);
    return snapshot.quotation;
}

async function studioServiceSales(customer,stranger,staff,request,project,version,file,product,stockItem){
    const cookie=customer.cookie;
    const admin=staff.cookie;
    const billing=(await call('/api/account/addresses',{cookie})).result[0].id;
    const config=(await call('/api/admin/studio/configuration',{cookie:admin})).result;
    await call('/api/admin/studio/professional-policy',{cookie:admin,method:'POST',status:204,body:{
        ...config.professional_policy,consultation_cents:1000,hourly_cents:1500,revision_cents:500,minimum_cents:0
    }});
    for(const mode of ['', '?scope=digital']){
        await call('/api/admin/studio/design-taxes'+mode,{cookie:admin,method:'POST',status:204,body:{province:'ON',basis_points:1300}});
    }
    const quoted=(await call('/api/admin/studio/services/'+request+'/quote',{cookie:admin,method:'POST',body:{
        cents:0,days:14,note:'Fixture professional fee schedule',pricing:{...servicePricing(4000),override_cents:4500},
        fees:{consultation:true,fixed:false,hours:2,revisions:1,deposit_cents:1001}
    }})).result;
    const quotePath='/api/studio/quotes/'+quoted.id;
    const quoteDocument = await quotationDocumentSmoke(quoted.id, customer, stranger);
    assert.deepEqual([quoteDocument.amount_cents, quoteDocument.deposit_cents], [4500, 1001]);
    await call(quotePath+'/decision',{cookie,method:'POST',status:204,body:{decision:'accepted'}});
    const review=(await call(quotePath+'/design?billing='+billing,{cookie})).result;
    assert.equal(review.terms.subtotal_cents,1001);
    assert.equal(review.terms.total_cents,1131);
    await call(quotePath+'/design?billing='+billing,{cookie:stranger.cookie,status:404});
    const deposit=(await call(quotePath+'/design',{cookie,method:'POST',body:{
        key:randomUUID(),billing,quote_version:review.quote_version
    }})).result.id;
    const waiting=(await call(quotePath+'/design',{cookie})).result;
    assert.equal(waiting.order_id,deposit);
    await call('/api/admin/orders/'+deposit,{cookie:admin,method:'POST',status:204,body:'confirm_payment'});
    const after=(await call(quotePath+'/design',{cookie})).result;
    assert.equal(after.terms.stage,'balance');
    assert.equal(after.terms.tax_cents,455);
    const designPromo={id:randomUUID(),code:'DESIGN-'+randomUUID().slice(0,8),enabled:true,kind:'fixed',amount:101,
        scopes:['design'],max_per_customer:1,membership_stack:false};
    await call('/api/admin/promotions',{cookie:admin,method:'POST',body:designPromo,status:204});
    const balance=(await call(quotePath+'/design?'+new URLSearchParams({promo_code:designPromo.code}),{cookie})).result;
    assert.equal(balance.terms.quote_cents,4500);
    assert.equal(balance.terms.subtotal_cents,3398);
    assert.equal(balance.terms.tax_cents,442);
    assert.equal(balance.terms.total_cents,3840);
    const payment=(await call(quotePath+'/design',{cookie,method:'POST',body:{
        key:randomUUID(),billing:null,promo_code:designPromo.code,quote_version:balance.quote_version
    }})).result.id;
    await call('/api/admin/orders/'+deposit+'/refunds',{cookie:admin,method:'POST',status:409,body:{
        key:randomUUID(),amount_cents:1131,reason:'Fixture blocked deposit refund',manual_returned:true
    }});
    await call('/api/admin/orders/'+payment,{cookie:admin,method:'POST',status:204,body:'confirm_payment'});
    const shared = '/api/admin/commerce/shared-expenses';
    const source = shared + '?project=' + project;
    const usage = randomUUID();
    sql(`WITH key AS (INSERT INTO studio_credentials(provider,nonce,sealed)
        VALUES('tripo',decode(repeat('00',12),'hex'),'fixture') RETURNING version)
        INSERT INTO studio_usage(id,user_id,project_id,provider,operation,model,credential_version,
            quote_micros,input_rate,output_rate,status,provider_cost,provider_currency,settled_at)
        SELECT '${usage}','${customer.id}','${project}','tripo','text','fixture',version,
            1,0,0,'released','0.105','USD',now() FROM key`);
    await call(source, {cookie,status:401});
    const data = (await call(source,{cookie:admin})).result;
    const lines = data.lines.filter(l => [deposit,payment].includes(l.order_id)).map(l => l.line_id);
    assert.equal(lines.length,2);
    const expense = {id:randomUUID(),usage_id:usage,lines,note:'Released fixture charge'};
    const post = (body,status=204,session=admin) => call(shared,{method:'POST',cookie:session,status,body});
    await post(expense,401,cookie);
    await post(expense,409);
    const exchange = {rate:'1.00',source:'Test fixture',effective_on:'2025-01-01'};
    const converted = {...expense,exchange};
    await post({...converted,lines:[lines[0],randomUUID()]},409);
    await Promise.all([post(converted),post(converted)]);
    await post({...converted,id:randomUUID()},409);
    const expenseHistory = async () => (await call(source,{cookie:admin})).result.history;
    const initial = (await expenseHistory())[0];
    assert.equal(initial.cad_cents,11);
    assert.deepEqual(initial.allocations.map(a=>a.cents).sort(),[3,8]);
    const correction = {id:randomUUID(),previous:expense.id,lines,note:'Correct fixture rate',
        exchange:{...exchange,rate:'2.00'}};
    await post(correction);
    await post({...correction,id:randomUUID()},409);
    await post({id:randomUUID(),design:{request,reference:randomUUID(),amount:'2.005',currency:'CAD'},
        lines,note:'Professional design invoice'});
    assert.equal((await expenseHistory()).length,3);
    assert.equal(sql("SELECT sum(cents) FROM commerce_shared_allocations WHERE kind='ai' AND order_id IN ('"+deposit+"','"+payment+"')"),'21');
    assert.equal(sql("SELECT sum(cents) FROM commerce_shared_allocations WHERE kind='design' AND order_id IN ('"+deposit+"','"+payment+"')"),'201');
    const contribution = (await call('/api/admin/commerce/orders/'+deposit+'/contribution',{cookie:admin})).result;
    assert.equal(contribution.categories.find(c=>c.cost.kind==='ai').cost.observed_cents,5);
    assert.equal(contribution.categories.find(c=>c.cost.kind==='design').cost.observed_cents,46);
    console.log('Shared expenses passed for permissions, released charges, rate corrections and exact splits.');
    console.log('Professional design smoke passed for itemized fees, deposits, discounted balances and frozen accepted quotes.');

    const op='/api/admin/studio/versions/'+version;
    await call(op+'/digital',{cookie:admin,method:'POST',status:204,body:{
        enabled:true,price_cents:2000,pricing:{...servicePricing(0),override_cents:2000},license:'personal',max_downloads:1,entitlement_days:30,license_terms:'Fixture personal-use license.'
    }});
    const content=Buffer.from(sql("SELECT encode(contents,'hex') FROM studio_files WHERE id='"+file+"'"),'hex');
    const artifact=(await call(op+'/digital-deliverable',{cookie:admin,method:'PUT',file:{name:'fixture.glb',bytes:content}})).result;
    assert.equal(artifact.saved,true);
    const artifactId=sql("SELECT artifact_id FROM studio_digital_policies WHERE version_id='"+version+"'");
    await call('/api/studio/projects/'+project+'/files/'+artifactId,{cookie,status:404});
    const digital='/api/studio/versions/'+version+'/digital';
    await call(digital+'?billing='+billing,{cookie:stranger.cookie,status:404});
    const publication=op+'/publication';
    const listing={title:'Public fixture '+randomUUID(),description:'Digital fixture',revision:0,rights_confirmed:true,published:true};
    await call(publication,{cookie,method:'POST',body:listing,status:401});
    await call(publication,{cookie:admin,method:'POST',body:{...listing,rights_confirmed:false},status:400});
    const published=(await call(publication,{cookie:admin,method:'POST',body:listing})).result;
    await call(publication,{cookie:admin,method:'POST',body:listing,status:409});
    const catalog=(await call('/api/catalog/digital?'+new URLSearchParams({license:'personal',q:listing.title}))).result;
    assert.deepEqual(catalog.items.map(item=>item.id),[published.id]);
    for (const id of [project,version,artifactId,customer.id]) assert.ok(!JSON.stringify(catalog).includes(id));
    const publicSale='/api/studio/digital/listings/'+published.id;
    const buyer=await account();
    await call('/api/cart/offers/public_digital/'+published.id,{cookie:buyer.cookie,method:'PUT',body:{saved:true},status:204});
    await call('/api/cart/offers/private_digital/'+version,{cookie:buyer.cookie,method:'PUT',body:{saved:true},status:404});
    await call('/api/cart/offers/private_digital/'+version,{cookie,method:'PUT',body:{saved:true},status:204});
    const buyerBilling=(await call('/api/account/addresses',{method:'POST',cookie:buyer.cookie,body:{
        label:'Billing',recipient:'Fixture buyer',line1:'3 Test Street',city:'Toronto',province:'ON',postal_code:'M5V 1A1'
    }})).result.id;
    {
    const mixed=await account();
    const shipping=(await call('/api/account/addresses',{cookie:mixed.cookie,method:'POST',body:{
        label:'Mixed fixture',recipient:'Fixture buyer',line1:'3 Test Street',city:'Toronto',province:'ON',postal_code:'M5V 1A1'
    }})).result.id;
    const offers=[{kind:'public_digital',source_id:published.id}];
    for (const quoted_cents of [3500,3600]) {
        const id=randomUUID();
        await call('/api/catalog/customization/'+product+'/requests/'+id,{cookie:mixed.cookie,method:'POST',status:204,body:{scale_percent:100,quantity:1}});
        await call('/api/admin/customization/requests/'+mixed.id+'/'+id,{cookie:admin,method:'POST',status:204,body:{quoted_cents,note:'Mixed fixture',validity_days:14}});
        offers.push({kind:'customization',source_id:id});
    }
    for (const offer of offers) {
        await call('/api/cart/offers/'+offer.kind+'/'+offer.source_id,{cookie:mixed.cookie,method:'PUT',status:204,body:{saved:true}});
    }
    await call('/api/cart/items/'+stockItem,{cookie:mixed.cookie,method:'PUT',status:204,body:{quantity:1}});
    const digitalCode='MIXED-DIGITAL-'+randomUUID().slice(0,8);
    await call('/api/admin/promotions',{cookie:admin,method:'POST',status:204,body:{id:randomUUID(),code:digitalCode,
        kind:'fixed',amount:100,scopes:['digital'],enabled:true,max_uses:1,max_per_customer:1,membership_stack:false}});
    const choice={include_cart:true,offers,shipping,service_promotion:{target:offers[0],codes:digitalCode}};
    const combined='/api/checkout/unified/';
    await call(combined+'review',{cookie:stranger.cookie,method:'POST',body:choice,status:409});
    const review=(await call(combined+'review',{cookie:mixed.cookie,method:'POST',body:choice})).result;
    assert.equal(review.subtotal_cents,10200);
    assert.equal(review.shipping_cents,2769);
    assert.equal(review.tax_cents,1686);
    assert.ok(review.payment_methods.includes('bank_transfer'));
    assert.ok(!review.payment_methods.includes('cash_on_collection'));
    const input={choice,key:randomUUID(),quote_version:review.quote_version,payment_method:'bank_transfer'};
    await call(combined+'confirm',{cookie:mixed.cookie,method:'POST',body:{...input,payment_method:'cash_on_collection'},status:409});
    const submit=()=>call(combined+'confirm',{cookie:mixed.cookie,method:'POST',body:input});
    const [one,two]=await Promise.all([submit(),submit()]);
    const mixedOrder=one.result.id;
    assert.equal(two.result.id,mixedOrder);
    await call(combined+'confirm',{cookie:mixed.cookie,method:'POST',body:{...input,payment_method:'stripe'},status:409});
    assert.equal(sql("SELECT count(*) FROM commerce_promotion_redemptions WHERE order_id='"+mixedOrder+"'"),'1');
    await call(combined+'confirm',{cookie:mixed.cookie,method:'POST',body:{...input,key:randomUUID()},status:409});
    assert.equal(sql("SELECT stock FROM catalog_products WHERE id='"+stockItem+"'"),'1');
    const combinedOrder=(await call('/api/orders/'+mixedOrder,{cookie:mixed.cookie})).result;
    assert.deepEqual(combinedOrder.items.map(row=>row.origin).sort(),['catalog_customized','catalog_customized','catalog_product','studio_digital']);
    assert.equal(combinedOrder.items.flatMap(row=>row.checkout_tax_evidence).reduce((sum,tax)=>sum+tax.amount_cents,0)
        +combinedOrder.checkout_tax_evidence.shipping_tax_cents,review.tax_cents);
    const line=combinedOrder.items.find(row=>row.origin==='studio_digital').id;
    const mixedDownload='/api/studio/digital/downloads/lines/'+line;
    await call(mixedDownload,{cookie:mixed.cookie,method:'POST',status:404});
    await call('/api/admin/orders/'+mixedOrder,{cookie:admin,method:'POST',status:204,body:'confirm_payment'});
    const activation=sql("SELECT activated_at FROM studio_digital_sales WHERE order_line_id='"+line+"'");
    assert.ok(activation);
    await call('/api/admin/orders/'+mixedOrder,{cookie:admin,method:'POST',status:204,body:'confirm_payment'});
    assert.equal(sql("SELECT activated_at FROM studio_digital_sales WHERE order_line_id='"+line+"'"),activation);
    await call(mixedDownload,{cookie:stranger.cookie,method:'POST',status:404});
    await call(mixedDownload,{cookie:mixed.cookie,method:'POST'});
    const physical=combinedOrder.items.find(row=>row.origin==='catalog_product');
    const physicalTax=physical.checkout_tax_evidence.reduce((sum,row)=>sum+row.amount_cents,0);
    const refundPath='/api/admin/orders/'+mixedOrder+'/refunds';
    const refundLine={key:randomUUID(),allocation:{kind:'line',line_id:physical.id,quantity:1},
        amount_cents:physical.unit_cents+physicalTax,reason:'Fixture line return',manual_returned:true};
    await call(refundPath,{cookie:admin,method:'POST',body:{...refundLine,amount_cents:refundLine.amount_cents+1},status:409});
    await call(refundPath,{cookie:admin,method:'POST',body:refundLine,status:204});
    await call(refundPath,{cookie:admin,method:'POST',body:refundLine,status:204});
    await call(refundPath,{cookie:admin,method:'POST',body:{...refundLine,key:randomUUID()},status:409});
    const shippingTax=combinedOrder.checkout_tax_evidence.shipping_tax_cents;
    const refundShipping={key:randomUUID(),allocation:{kind:'shipping'},amount_cents:combinedOrder.shipping_cents+shippingTax,
        reason:'Fixture shipping refund',manual_returned:true};
    await call(refundPath,{cookie:admin,method:'POST',body:refundShipping,status:204});
    await call(refundPath,{cookie:admin,method:'POST',body:{...refundShipping,key:randomUUID()},status:409});
    assert.equal(sql("SELECT sum(tax_cents) FROM commerce_order_refund_tax WHERE order_id='"+mixedOrder+"'"),String(physicalTax+shippingTax));
    assert.equal(sql("SELECT revoked_at IS NULL FROM studio_digital_sales WHERE order_line_id='"+line+"'"),'t');
    const collectionId=randomUUID();
    await call('/api/catalog/customization/'+product+'/requests/'+collectionId,{cookie:mixed.cookie,method:'POST',status:204,body:{scale_percent:100,quantity:1}});
    await call('/api/admin/customization/requests/'+mixed.id+'/'+collectionId,{cookie:admin,method:'POST',status:204,body:{quoted_cents:3555,note:'Combined pickup fixture',validity_days:14}});
    await call('/api/cart/offers/customization/'+collectionId,{cookie:mixed.cookie,method:'PUT',status:204,body:{saved:true}});
    await call('/api/cart/items/'+stockItem,{cookie:mixed.cookie,method:'PUT',status:204,body:{quantity:1}});
    const pickupCode='MIXED-CUSTOM-'+randomUUID().slice(0,8);
    await call('/api/admin/promotions',{cookie:admin,method:'POST',status:204,body:{id:randomUUID(),code:pickupCode,
        kind:'fixed',amount:55,scopes:['customized'],enabled:true,max_uses:1,max_per_customer:1,membership_stack:false}});
    const pickupOffer={kind:'customization',source_id:collectionId};
    const pickupChoice={include_cart:true,offers:[pickupOffer],service_promotion:{target:pickupOffer,codes:pickupCode}};
    const pickupReview=(await call(combined+'review',{cookie:mixed.cookie,method:'POST',body:pickupChoice})).result;
    assert.equal(pickupReview.subtotal_cents,4700);
    assert.equal(pickupReview.shipping_cents,0);
    const pickup=(await call(combined+'confirm',{cookie:mixed.cookie,method:'POST',body:{choice:pickupChoice,key:randomUUID(),quote_version:pickupReview.quote_version}})).result.id;
    assert.equal(sql("SELECT stock FROM catalog_products WHERE id='"+stockItem+"'"),'0');
    await call('/api/orders/'+pickup+'/cancel',{cookie:mixed.cookie,method:'POST',status:204});
    assert.equal(sql("SELECT stock FROM catalog_products WHERE id='"+stockItem+"'"),'1');
    await mixedCollectionSmoke(admin,published.id,stockItem);
    console.log('Unified checkout passed for exact taxes, physical shipping, concurrent retries, stock and paid digital access.');
    }
    const buyerQuote=(await call(publicSale+'?billing='+buyerBilling,{cookie:buyer.cookie})).result;
    assert.equal(buyerQuote.quote.offer.title,listing.title);
    assert.equal(buyerQuote.quote.offer.artifact_id,undefined);
    const orderInput={key:randomUUID(),billing:buyerBilling,quote_version:buyerQuote.quote_version};
    const publicOrder=(await call(publicSale,{cookie:buyer.cookie,method:'POST',body:orderInput})).result.id;
    await call(publication,{cookie:admin,method:'POST',body:{...listing,published:false,revision:published.revision}});
    await call(publicSale+'?billing='+buyerBilling,{cookie:buyer.cookie,status:404});
    assert.equal((await call(publicSale,{cookie:buyer.cookie,method:'POST',body:orderInput})).result.id,publicOrder);
    const publicDownload='/api/studio/digital/downloads/'+publicOrder;
    await call(publicDownload,{cookie:buyer.cookie,method:'POST',status:404});
    await call('/api/admin/orders/'+publicOrder,{cookie:admin,method:'POST',status:204,body:'confirm_payment'});
    await call(publicDownload,{cookie,method:'POST',status:404});
    await call(publicDownload,{cookie:buyer.cookie,method:'POST'});
    console.log('Public digital catalog passed for rights, privacy, withdrawal, replay and buyer-scoped entitlements.');
    const digitalReview=(await call(digital+'?billing='+billing,{cookie})).result;
    assert.equal(digitalReview.quote.offer.artifact_id,undefined);
    assert.equal(digitalReview.quote.offer.license_terms,'Fixture personal-use license.');
    const digitalOrder=(await call(digital,{cookie,method:'POST',body:{key:randomUUID(),billing,quote_version:digitalReview.quote_version}})).result.id;
    assert.equal((await call('/api/cart',{cookie})).result.saved_offers.some(row=>row.source_id===version),false);
    assert.equal((await call('/api/cart',{cookie:buyer.cookie})).result.saved_offers.some(row=>row.source_id===published.id),false);
    const download='/api/studio/digital/downloads/'+digitalOrder;
    const sale=(await call('/api/studio/digital/downloads',{cookie})).result.find(row=>row.id===digitalOrder);
    assert.ok(sale.order_line_id);
    const lineDownload='/api/studio/digital/downloads/lines/'+sale.order_line_id;
    await call(download,{cookie,method:'POST',status:404,body:{}});
    await call(lineDownload,{cookie,method:'POST',status:404});
    await call('/api/admin/orders/'+digitalOrder,{cookie:admin,method:'POST',status:204,body:'confirm_payment'});
    await call(download,{cookie:stranger.cookie,method:'POST',status:404,body:{}});
    await call(lineDownload,{cookie:stranger.cookie,method:'POST',status:404});
    const fetchDownload=path=>fetch(new URL(path,app),{method:'POST',headers:{Origin:app.origin,Cookie:cookie}});
    const responses=await Promise.all([fetchDownload(download),fetchDownload(lineDownload)]);
    assert.deepEqual(responses.map(r=>r.status).sort(),[200,404]);
    const delivered=responses.find(r=>r.ok);
    assert.deepEqual(Buffer.from(await delivered.arrayBuffer()),content);
    await call('/api/admin/orders/'+digitalOrder+'/refunds',{cookie:admin,method:'POST',status:204,body:{
        key:randomUUID(),amount_cents:2260,reason:'Fixture digital refund',manual_returned:true
    }});
    const history=(await call('/api/studio/digital/downloads',{cookie})).result;
    assert.equal(history.find(row=>row.id===digitalOrder).revoked,true);
    const discount={id:randomUUID(),code:'DIGITAL-'+randomUUID().slice(0,8),kind:'percent',amount:10000,
        scopes:['digital'],enabled:true,max_uses:1,max_per_customer:1,membership_stack:false};
    await call('/api/admin/promotions',{cookie:admin,method:'POST',body:discount,status:204});
    const choices={billing,promo_code:discount.code};
    const free=(await call(digital+'?'+new URLSearchParams(choices),{cookie})).result;
    assert.equal(free.quote.total_cents,0);
    assert.equal(free.quote.promotion.discount_cents,2000);
    const freePurchase={...choices,key:randomUUID(),quote_version:free.quote_version};
    const licensed=(await call(digital,{cookie,method:'POST',body:freePurchase})).result.id;
    assert.equal((await call(digital,{cookie,method:'POST',body:freePurchase})).result.id,licensed);
    assert.equal((await call('/api/orders/'+licensed,{cookie})).result.status,'paid');
    await call('/api/studio/digital/downloads/'+licensed,{cookie,method:'POST',body:{}});
    console.log('Digital promotion smoke passed for single redemption and zero-payment entitlement.');
    console.log('Digital sales smoke passed for payment gating, ownership, concurrent download cap and refund revocation.');
}

async function curvedPersonalization(customer,stranger,staff){
    const cookie=customer.cookie;
    const radius=20, height=40, segments=64;
    const rows=[];
    for(const z of [-height/2,height/2]){
        for(let i=0;i<segments;i++){
            const angle=i*2*Math.PI/segments;
            rows.push('v '+[radius*Math.cos(angle),radius*Math.sin(angle),z].join(' '));
        }
    }
    for(let i=0;i<segments;i++){
        const j=(i+1)%segments;
        rows.push('f '+[i+1,j+1,segments+i+1].join(' '),'f '+[j+1,segments+j+1,segments+i+1].join(' '));
    }
    for(let i=1;i<segments-1;i++){
        rows.push('f '+[1,i+2,i+1].join(' '),'f '+[segments+1,segments+i+1,segments+i+2].join(' '));
    }
    const project=(await call('/api/studio/projects',{cookie,method:'POST',body:{method:'upload',title:'Fixture cylinder relief'}})).result.id;
    const path='/api/studio/projects/'+project;
    const model=(await call(path+'/files',{cookie,method:'PUT',file:{name:'cylinder.obj',bytes:Buffer.from(rows.join('\n'))}})).result;
    const admin='/api/admin/studio/projects/'+project+'/versions/';
    const approve=id=>call(admin+id+'/review',{cookie:staff.cookie,method:'POST',status:204,
        body:{decision:'approved',note:'Fixture cylindrical solidity'}});
    await approve(model.version);
    const version=(await call(path+'/versions/'+model.version+'/resize',{cookie,method:'POST',body:{
        width_mm:40,height_mm:40,depth_mm:40
    }})).result.version;
    await approve(version);
    const read=async()=>(await call(path,{cookie})).result;
    const before=await read();
    const bounds=before.versions.find(row=>row.id===version).geometry;
    const angle=Math.PI/segments;
    const outward_normal=[Math.cos(angle),Math.sin(angle),0];
    const point_mm=outward_normal.map(value=>value*radius*Math.cos(angle));
    const surface={point_mm,outward_normal,rotation_deg:17};
    const base={revision:before.revision,relief:'raised',pixel_pitch_mm:2,depth_mm:1,offset_x_mm:0,offset_z_mm:0,surface};
    const logo=path+'/versions/'+version+'/personalize-logo';
    const artwork={...base,relief:'recessed',quarter_turns:0,rights_confirmed:true,png_base64:logoPng};
    await call(logo,{cookie:stranger.cookie,method:'POST',body:artwork,status:404});
    const result=(await call(logo,{cookie,method:'POST',body:{...artwork,preview_only:true}}));
    assert.ok(result.result.startsWith('glTF'));
    assert.equal((await read()).revision,before.revision);
    const child=(await call(logo,{cookie,method:'POST',body:artwork})).result.version;
    const preview=await read();
    const saved=preview.versions.find(row=>row.id===child);
    assert.equal(saved.parent_id,version);
    assert.equal(saved.geometry.closed_edges,true);
    assert.ok(saved.geometry.solid_volume<bounds.solid_volume);
    assert.equal(saved.review,null);
    await call(path+'/files/'+saved.file_id,{cookie,status:404});
    await approve(child);
    const planar=path+'/versions/'+version+'/personalize';
    await call(planar,{cookie,method:'POST',status:422,body:{...base,revision:preview.revision,text:'I',preview_only:true,
        surface:{...surface,point_mm:[...point_mm.slice(0,2),19.5]}}});
    const lettering=(await call(planar,{cookie,method:'POST',body:{...base,revision:preview.revision,text:'I',surface:{...surface,rotation_deg:0}}})).result.version;
    const raised=(await read()).versions.find(row=>row.id===lettering);
    assert.equal(raised.geometry.closed_edges,true);
    assert.ok(raised.geometry.solid_volume>bounds.solid_volume);
    await approve(lettering);
    console.log('Cylinder relief passed private preview, text and logo volume, review gating and end clearance.');
    return {project,version,lettering};
}

async function printablePersonalization(customer,stranger,staff){
    const cookie=customer.cookie;
    const project=(await call('/api/studio/projects',{cookie,method:'POST',body:{title:'Fixture printable text',method:'upload'}})).result.id;
    const path='/api/studio/projects/'+project;
    const points=[[0,0,0],[60,0,0],[60,0,35],[0,0,35],[0,8,0],[60,8,0],[60,8,35],[0,8,35]];
    const quads=[[0,1,2,3],[4,7,6,5],[0,4,5,1],[1,5,6,2],[2,6,7,3],[3,7,4,0]];
    const facets=quads.flatMap(([a,b,c,d])=>[[a,b,c],[a,c,d]].flatMap(face=>[
        'facet normal 0 0 0','outer loop',...face.map(i=>'vertex '+points[i].join(' ')),'endloop','endfacet',
    ]));
    const source=(await call(path+'/files',{cookie,method:'PUT',file:{name:'box.stl',bytes:Buffer.from(['solid box',...facets,'endsolid box'].join('\n'))}})).result.version;
    const approve=version=>call('/api/admin/studio/projects/'+project+'/versions/'+version+'/review',{cookie:staff.cookie,method:'POST',status:204,body:{decision:'approved',note:'Verified box fixture.'}});
    await approve(source);
    const scaled=(await call(path+'/versions/'+source+'/resize',{cookie,method:'POST',body:{width_mm:60,height_mm:8,depth_mm:35}})).result.version;
    await approve(scaled);
    const exportPath=path+'/versions/'+scaled+'/export/';
    const pending=(await call('/api/studio/projects',{cookie,method:'POST',body:{title:'Fixture pending export',method:'upload'}})).result.id;
    const pendingPath='/api/studio/projects/'+pending;
    const imported=(await call(pendingPath+'/files',{cookie,method:'PUT',file:{name:'unreviewed.stl',bytes:Buffer.from(['solid box',...facets,'endsolid box'].join('\n'))}})).result.version;
    await call(pendingPath+'/versions/'+imported+'/export/glb',{cookie,status:404});
    await call(exportPath+'glb',{cookie:stranger.cookie,status:404});
    for(const [format,mime] of Object.entries({glb:'model/gltf-binary',gltf:'model/gltf+json',stl:'model/stl',obj:'model/obj','3mf':'model/3mf'})){
        const download=await fetch(new URL(exportPath+format,app),{headers:{Cookie:cookie}});
        assert.equal(download.status,200,format);
        assert.equal(download.headers.get('content-type'),mime);
        assert.equal(download.headers.get('cache-control'),'private, no-store');
        assert.match(download.headers.get('content-disposition'),/^attachment;/);
        assert.ok((await download.arrayBuffer()).byteLength>0,format);
    }
    console.log('Local model exports passed private review and format checks.');
    const before=(await call(path,{cookie})).result;
    const wall=path+'/versions/'+scaled+'/wall-thickness?threshold_mm=9';
    await call(wall,{cookie:stranger.cookie,status:404});
    await call(path+'/versions/'+scaled+'/wall-thickness?threshold_mm=101',{cookie,status:400});
    const diagnostics=(await call(wall,{cookie})).result;
    assert.equal(diagnostics.method,'sampled_inward_rays');
    assert.ok(Math.abs(diagnostics.report.sampled_min_mm-8)<1e-6);
    assert.equal(diagnostics.report.review_required,true);
    assert.ok(diagnostics.report.thinner_than_threshold>0);
    assert.deepEqual((await call('/api/admin/studio/projects/'+project+'/versions/'+scaled+'/wall-thickness?threshold_mm=9',{cookie:staff.cookie})).result,
        diagnostics);
    console.log('Wall diagnostics passed private isolated sampling and bounded threshold checks.');
    const endpoint=path+'/versions/'+scaled+'/personalize';
    const body={revision:before.revision,text:'A1',relief:'raised',pixel_pitch_mm:2,depth_mm:1,offset_x_mm:0,offset_z_mm:0};
    await call(endpoint,{cookie:stranger.cookie,method:'POST',body,status:404});
    await call(endpoint,{cookie,method:'POST',body:{...body,offset_x_mm:100},status:422});
    assert.ok((await call(endpoint,{cookie,method:'POST',body:{...body,preview_only:true}})).result.startsWith('glTF'));
    assert.equal((await call(path,{cookie})).result.revision,before.revision);
    const saved=(await call(endpoint,{cookie,method:'POST',body})).result.version;
    const after=(await call(path,{cookie})).result;
    const shaped=after.versions.find(version=>version.id===saved);
    assert.equal(shaped.parent_id,scaled);
    assert.deepEqual(shaped.geometry.dimensions,[60,9,35]);
    assert.equal(shaped.geometry.closed_edges,true);
    assert.equal(shaped.review,null);
    await call(endpoint,{cookie,method:'POST',body,status:409});
    await call(path+'/files/'+shaped.file_id,{cookie,status:404});
    await approve(saved);
    await call(path+'/files/'+shaped.file_id,{cookie});
    const beforeLogo=(await call(path,{cookie})).result;
    const logoEndpoint=path+'/versions/'+scaled+'/personalize-logo';
    const {text,...placement}=body;
    const logoBody={...placement,revision:beforeLogo.revision,relief:'recessed',quarter_turns:1,rights_confirmed:true,png_base64:logoPng};
    await call(logoEndpoint,{cookie:stranger.cookie,method:'POST',body:logoBody,status:404});
    await call(logoEndpoint,{cookie,method:'POST',body:{...logoBody,rights_confirmed:false},status:400});
    await call(logoEndpoint,{cookie,method:'POST',body:{...logoBody,png_base64:'PHN2Zy8+'},status:422});
    assert.ok((await call(logoEndpoint,{cookie,method:'POST',body:{...logoBody,preview_only:true}})).result.startsWith('glTF'));
    const logoVersion=(await call(logoEndpoint,{cookie,method:'POST',body:logoBody})).result.version;
    const engraved=(await call(path,{cookie})).result.versions.find(version=>version.id===logoVersion);
    assert.equal(engraved.parent_id,scaled);
    assert.deepEqual(engraved.geometry.dimensions,[60,8,35]);
    assert.ok(Math.abs(engraved.geometry.solid_volume-(60*8*35-4.5))<0.00001);
    assert.equal(engraved.review,null);
    const reference_id=(await call(path+'/files',{cookie,method:'PUT',file:{name:'logo.png',bytes:Buffer.from(logoPng,'base64')}})).result.id;
    await call(path+'/services',{cookie,method:'POST',body:{kind:'professional',source_version:scaled,reference_id,instructions:'Place a logo on the curved attachment.'}});
    await call(path+'/files/'+reference_id,{cookie,method:'DELETE',status:409});
    const requests=(await call(path,{cookie})).result.requests;
    assert.ok(requests.some(request=>request.version_id===scaled && request.professional_reference_id===reference_id && request.professional_instructions==='Place a logo on the curved attachment.'));
    const current=(await call(path,{cookie})).result;
    const positionEndpoint=path+'/versions/'+scaled+'/position';
    const positionBody={revision:current.revision,placement:'translate',x_mm:5,y_mm:2,z_mm:-10};
    await call(positionEndpoint,{cookie:stranger.cookie,method:'POST',body:positionBody,status:404});
    const position=(await call(positionEndpoint,{cookie,method:'POST',body:positionBody})).result.version;
    await call(positionEndpoint,{cookie,method:'POST',body:positionBody,status:409});
    const moved=(await call(path,{cookie})).result.versions.find(version=>version.id===position);
    assert.equal(moved.parent_id,scaled);
    assert.deepEqual(moved.geometry.dimensions,[60,8,35]);
    assert.equal(moved.review,null);
    const solidEndpoint=path+'/versions/'+scaled+'/solid-edit';
    const snapshot=(await call(path,{cookie})).result;
    const solidBody={revision:snapshot.revision,edit:{operation:'subtract',
        tool:{shape:'cylinder',diameter_mm:4,height_mm:12},center_mm:[30,4,17.5],rotation_deg:[90,0,0]}};
    await call(solidEndpoint,{cookie:stranger.cookie,method:'POST',body:solidBody,status:404});
    const cutPreview=await call(solidEndpoint,{cookie,method:'POST',body:{...solidBody,preview_only:true}});
    assert.ok(cutPreview.result.startsWith('glTF'));
    assert.equal(cutPreview.headers.get('cache-control'),'private, no-store');
    assert.equal((await call(path,{cookie})).result.revision,snapshot.revision);
    const cut=(await call(solidEndpoint,{cookie,method:'POST',body:solidBody})).result.version;
    await call(solidEndpoint,{cookie,method:'POST',body:solidBody,status:409});
    const updated=(await call(path,{cookie})).result;
    const cutVersion=updated.versions.find(version=>version.id===cut);
    assert.equal(cutVersion.parent_id,scaled);
    assert.equal(cutVersion.review,null);
    assert.equal(cutVersion.geometry.closed_edges,true);
    assert.deepEqual(cutVersion.geometry.dimensions,[60,8,35]);
    assert.ok(Math.abs(cutVersion.geometry.solid_volume-(60*8*35-8*128*Math.sin(2*Math.PI/64)))<0.001);
    assert.deepEqual(updated.versions.find(version=>version.id===scaled).geometry,
        snapshot.versions.find(version=>version.id===scaled).geometry);
    await call(path+'/files/'+cutVersion.file_id,{cookie,status:404});
    await approve(cut);
    await call(path+'/files/'+cutVersion.file_id,{cookie:stranger.cookie,status:404});
    await call(path+'/files/'+cutVersion.file_id,{cookie});
    console.log('Solid drilling passed for closed geometry, exact bounds, private previews, and immutable version lineage.');
    const planarBody={...body,revision:updated.revision,text:'A',surface:{
        point_mm:[30,8,17.5],outward_normal:[0,1,0],rotation_deg:23}};
    await call(endpoint,{cookie,method:'POST',body:{...planarBody,preview_only:true,
        surface:{...planarBody.surface,point_mm:[1,8,17.5]}},status:422});
    const raised=(await call(endpoint,{cookie,method:'POST',body:planarBody})).result.version;
    const planar=(await call(path,{cookie})).result.versions.find(version=>version.id===raised);
    assert.equal(planar.parent_id,scaled);
    assert.equal(planar.review,null);
    assert.equal(planar.geometry.closed_edges,true);
    assert.deepEqual(planar.geometry.dimensions,[60,9,35]);
    assert.ok(Math.abs(planar.geometry.solid_volume-(60*8*35+18*2.25))<0.001);
    const layers='<svg xmlns="http://www.w3.org/2000/svg"><path fill-rule="evenodd" d="M0 0H20V20H0Z M5 5H15V15H5Z"/><rect x="26" y="4" width="8" height="8"/></svg>';
    const extraction={format:'svg',file_base64:Buffer.from(layers).toString('base64'),rights_confirmed:true,
        threshold:128,invert:false,size_mm:30,simplify_mm:0.05,minimum_feature_mm:0.5};
    const filteredContoursEndpoint='/api/studio/logo-contours';
    const fullArtwork=(await call(filteredContoursEndpoint,{cookie,method:'POST',body:extraction})).result;
    const component=(await call(filteredContoursEndpoint,{cookie,method:'POST',body:{...extraction,component:1}})).result;
    assert.equal(fullArtwork.component_count,2);
    assert.equal(fullArtwork.contours.length,3);
    assert.equal(component.contours.length,2);
    await call(filteredContoursEndpoint,{cookie,method:'POST',body:{...extraction,component:3},status:422});
    const componentBody={preview_only:true,revision:planarBody.revision+1,edit:{
        artwork:{...extraction,component:1},surface:planarBody.surface,raised:true,depth_mm:1
    }};
    assert.ok((await call(path+'/versions/'+scaled+'/personalize-contours',{cookie,method:'POST',body:componentBody})).result.startsWith('glTF'));
    console.log('Artwork filtering passed outline preview, holes and isolated component relief.');
    const planarLogo={...logoBody,revision:planarBody.revision+1,surface:planarBody.surface};
    assert.ok((await call(logoEndpoint,{cookie,method:'POST',body:{...planarLogo,preview_only:true}})).result.startsWith('glTF'));
    let fixtureFont;
    if(process.env.STUDIO_SMOKE_PRINT_FONT){
        const library='/api/admin/studio/print-fonts';
        const upload={label:'Fixture Noto Sans',license:'SIL OFL 1.1, Noto Project Authors',
            fabrication_rights_confirmed:true,font_base64:readFileSync(process.env.STUDIO_SMOKE_PRINT_FONT).toString('base64')};
        await call(library,{cookie,method:'GET',status:401});
        await call(library,{cookie:staff.cookie,method:'POST',body:{...upload,font_base64:'bm90LWEtZm9udA=='},status:422});
        const font=(await call(library,{cookie:staff.cookie,method:'POST',body:upload})).result.id;
        const toggle=(enabled)=>call(library+'/'+font,{cookie:staff.cookie,method:'PATCH',body:{enabled},status:204});
        const catalog=()=>call('/api/studio/print-fonts',{cookie}).then(result=>result.result);
        assert.ok(!(await catalog()).some(entry=>entry.id===font));
        await toggle(true);
        assert.deepEqual((await catalog()).find(entry=>entry.id===font),{label:upload.label,id:font});
        const fontEndpoint=path+'/versions/'+scaled+'/personalize-font';
        const fontBody={revision:planarLogo.revision,text:{font,content:'O\nÉ',size_mm:11,spacing_mm:1,
            alignment:'center',raised:true,depth_mm:1,surface:planarBody.surface}};
        await call(fontEndpoint,{cookie:stranger.cookie,method:'POST',body:fontBody,status:404});
        await call(fontEndpoint,{cookie,method:'POST',body:{...fontBody,text:{...fontBody.text,content:'🙂'}},status:422});
        const glyphPreview=(await call(fontEndpoint,{cookie,method:'POST',body:{...fontBody,preview_only:true}})).result;
        assert.ok(glyphPreview.startsWith('glTF'));
        const glyphVersion=(await call(fontEndpoint,{cookie,method:'POST',body:fontBody})).result.version;
        const printed=(await call(path,{cookie})).result.versions.find(version=>version.id===glyphVersion);
        assert.equal(printed.parent_id,scaled);
        assert.equal(printed.review,null);
        assert.equal(printed.geometry.closed_edges,true);
        assert.deepEqual(printed.geometry.dimensions,[60,9,35]);
        assert.ok(printed.geometry.solid_volume>60*8*35);
        await toggle(false);
        assert.ok(!(await catalog()).some(entry=>entry.id===font));
        await call(fontEndpoint,{cookie,method:'POST',body:{...fontBody,revision:fontBody.revision+1},status:404});
        console.log('Licensed font relief passed for restricted administration, Unicode outlines, immutable geometry and font withdrawal.');
        await toggle(true);
        fixtureFont=font;
    }
    const contourEndpoint='/api/studio/logo-contours';
    const artwork={format:'svg',file_base64:Buffer.from(contourSvg).toString('base64'),rights_confirmed:true,
        size_mm:20,threshold:128,invert:false};
    await call(contourEndpoint,{method:'POST',body:artwork,status:401});
    const contours=(await call(contourEndpoint,{cookie,method:'POST',body:artwork})).result.contours;
    assert.equal(contours.length,2);
    const beforeContour=(await call(path,{cookie})).result;
    const outlineEndpoint=path+'/versions/'+scaled+'/personalize-contours';
    const outline={revision:beforeContour.revision,edit:{artwork,raised:false,depth_mm:1,
        surface:{...planarBody.surface,rotation_deg:0}}};
    const tracedPreview=await call(outlineEndpoint,{cookie,method:'POST',body:{...outline,preview_only:true}});
    assert.ok(tracedPreview.result.startsWith('glTF'));
    const tracedId=(await call(outlineEndpoint,{cookie,method:'POST',body:outline})).result.version;
    const traced=(await call(path,{cookie})).result.versions.find(version=>version.id===tracedId);
    assert.equal(traced.parent_id,scaled);
    assert.equal(traced.review,null);
    assert.equal(traced.geometry.closed_edges,true);
    assert.ok(Math.abs(traced.geometry.solid_volume-(60*8*35-300))<0.0001);
    await approve(position);
    const afterLogo=(await call(path,{cookie})).result;
    const transformEndpoint=id=>path+'/versions/'+id+'/transform';
    const compose={revision:afterLogo.revision,edit:{operation:'union',tool:{shape:'version',version:position},
        center_mm:[0,0,0],rotation_deg:[0,0,0]}};
    await call(solidEndpoint,{cookie,method:'POST',body:{...compose,edit:{...compose.edit,
        tool:{shape:'version',version:randomUUID()}}},status:404});
    const combined=(await call(solidEndpoint,{cookie,method:'POST',body:compose})).result.version;
    const combinedVersion=(await call(path,{cookie})).result.versions.find(version=>version.id===combined);
    assert.deepEqual(combinedVersion.geometry.dimensions,[65,10,45]);
    assert.ok(Math.abs(combinedVersion.geometry.solid_volume-25350)<0.0001);
    assert.equal(combinedVersion.parent_id,scaled);
    const convert={revision:compose.revision+1,edit:{operation:'convert_units',from:'centimetre'}};
    const converted=(await call(transformEndpoint(source),{cookie,method:'POST',body:convert})).result.version;
    const convertedVersion=(await call(path,{cookie})).result.versions.find(version=>version.id===converted);
    assert.deepEqual(convertedVersion.geometry.dimensions,[600,80,350]);
    const mirror={revision:convert.revision+1,edit:{operation:'mirror',axis:'x'}};
    assert.ok((await call(transformEndpoint(scaled),{cookie,method:'POST',body:{...mirror,preview_only:true}})).result.startsWith('glTF'));
    const duplicate={revision:mirror.revision,edit:{operation:'duplicate',axis:'x',gap_mm:5}};
    const copied=(await call(transformEndpoint(scaled),{cookie,method:'POST',body:duplicate})).result.version;
    const copy=(await call(path,{cookie})).result.versions.find(version=>version.id===copied);
    assert.deepEqual(copy.geometry.dimensions,[125,8,35]);
    assert.ok(Math.abs(copy.geometry.solid_volume-33600)<0.0001);
    await approve(copied);
    const extracted=(await call(transformEndpoint(copied),{cookie,method:'POST',body:{
        revision:duplicate.revision+1,edit:{operation:'extract_component',index:2}}})).result.version;
    const piece=(await call(path,{cookie})).result.versions.find(version=>version.id===extracted);
    assert.equal(piece.parent_id,copied);
    assert.deepEqual(piece.geometry.dimensions,[60,8,35]);
    assert.ok(Math.abs(piece.geometry.solid_volume-16800)<0.0001);
    const adminRoot='/api/admin/studio';
    const provider=(await call(adminRoot+'/configuration',{cookie:staff.cookie})).result.providers.find(item=>item.name==='tripo');
    assert.equal(provider.enabled,false);
    await call(adminRoot+'/providers/tripo',{cookie:staff.cookie,method:'POST',status:204,
        body:{...provider,mesh_segmentation_enabled:true,mesh_completion_enabled:true}});
    const controls=(await call(adminRoot+'/configuration',{cookie:staff.cookie})).result.providers.find(item=>item.name==='tripo');
    assert.equal(controls.mesh_segmentation_enabled,true);
    assert.equal(controls.mesh_completion_enabled,true);
    for(const [operation,credit_units] of [['mesh_segmentation',2],['mesh_completion',3]]){
        await call(adminRoot+'/generation-prices',{cookie:staff.cookie,method:'POST',status:204,
            body:{user_id:customer.id,operation,credit_units}});
    }
    const revision=(await call(path,{cookie})).result.revision;
    await call(path+'/processing',{cookie,method:'POST',status:503,body:{
        id:randomUUID(),revision,version:scaled,operation:'mesh_segmentation',consent:true,
        granularity:'balanced',split_by_connectivity:true,authorized_units:2}});
    await call(adminRoot+'/providers/tripo',{cookie:staff.cookie,method:'POST',status:204,body:provider});
    console.log('Tripo settings and separate credit prices passed authenticated HTTP with provider submission disabled.');
    const optionRoot=adminRoot+'/manufacturing-options';
    const material='Fixture materials '+randomUUID();
    const labels=['Blue '+randomUUID(),'White '+randomUUID()];
    const swatches=labels.map(()=>randomUUID());
    await call(optionRoot,{cookie,status:401});
    await call(adminRoot+'/materials',{cookie:staff.cookie,method:'POST',status:204,body:{
        name:material,enabled:true,density_mg_per_cm3:1240,cents_per_kg:2500,speed_mm3_per_minute:750,
        printer_cents_hour:1200,labor_cents:200,setup_cents:300,shell_microns:800,infill_percent:20,
        support_percent:10,waste_percent:5,margin_basis_points:1000,minimum_cents:0,
        printer_width_mm:200,printer_height_mm:200,printer_depth_mm:200}});
    for(const [index,id] of swatches.entries()){
        await call(optionRoot+'/swatch',{cookie:staff.cookie,method:'POST',status:204,
            body:{id,label:labels[index],hex:index?'#ffffff':'#2563eb',enabled:true}});
    }
    const profile={id:randomUUID(),revision:0,material,technology:'FFF',specification:'Fixture filament profile',
        material_premium_cents:31,max_colors:2,enabled:true,colors:swatches.map((id,index)=>({id,premium_cents:11+index*6})),
        finishes:[{label:'Matte',premium_cents:23}]};
    await call(optionRoot+'/profile',{cookie:staff.cookie,method:'POST',status:204,body:profile});
    await call(optionRoot+'/profile',{cookie:staff.cookie,method:'POST',status:409,body:profile});
    assert.ok((await call('/api/studio/manufacturing-options',{cookie})).result.some(item=>item.id===profile.id));
    const existingOffer=sql('SELECT o.id FROM manufacturing_partner_offers o JOIN manufacturing_partner_locations l ON l.id=o.location_id WHERE o.enabled AND l.enabled AND l.ships_to_ravan AND cardinality(l.regions)>0 LIMIT 1');
    for(const label of labels){
        sql("INSERT INTO manufacturing_partner_offers(id,partner_id,location_id,technology,material,color,finish,width_mm,depth_mm,height_mm,unit_cents,setup_cents,shipping_cents,min_quantity,turnaround_days,restrictions,enabled) "+
            "SELECT gen_random_uuid(),partner_id,location_id,'FFF','"+material+"','"+label+"','Matte',width_mm,depth_mm,height_mm,unit_cents,setup_cents,shipping_cents,1,turnaround_days,restrictions,true "+
            "FROM manufacturing_partner_offers WHERE id='"+existingOffer+"'");
    }
    await approve(extracted);
    const optionPath=path+'/manufacturing-options';
    const selection={revision:(await call(path,{cookie})).result.revision,version:extracted,profile:profile.id,colors:swatches,finish:'Matte'};
    await call(optionPath,{cookie:stranger.cookie,method:'POST',body:selection,status:404});
    await call(optionPath,{cookie,method:'POST',body:{...selection,colors:[randomUUID()]},status:422});
    const selectOptions=async()=>{
        selection.revision=(await call(path,{cookie})).result.revision;
        return (await call(optionPath,{cookie,method:'POST',body:selection})).result;
    };
    assert.equal((await selectOptions()).partners_listing_options,0);
    const capability=sql("SELECT id FROM manufacturing_partner_offers WHERE material='"+material+"' AND color='"+labels[0]+"'");
    const supplier=sql("SELECT partner_id FROM manufacturing_partner_offers WHERE id='"+capability+"'");
    const partnerRoot='/api/admin/manufacturing/partners/'+supplier;
    const capabilityRecord=(await call(partnerRoot,{cookie:staff.cookie})).result.offers.find(item=>item.id===capability);
    const configureCapability=(fields,status=204)=>call(partnerRoot+'/offers',{cookie:staff.cookie,method:'POST',status,
        body:{...capabilityRecord,additional_colors:[labels[1]],max_colors:2,tolerance_microns:200,minimum_feature_microns:400,...fields}});
    await configureCapability({max_colors:3},400);
    await configureCapability({});
    const selected=await selectOptions();
    assert.equal(selected.unit_premium_cents,82);
    assert.equal(selected.partners_listing_options,1);
    const location=(await call(partnerRoot,{cookie:staff.cookie})).result.locations.find(item=>item.id===capabilityRecord.location_id);
    const partnerSpec={technology:'FFF',material,color:labels[0],finish:'Matte',additional_colors:[labels[1]],
        width_mm:60,depth_mm:35,height_mm:8,quantity:1,province:location.regions[0],destination:'ravan',
        instructions:'Fixture multicolor tolerances',tolerance_microns:250,minimum_feature_microns:450};
    const capabilities=async fields=>(await call('/api/admin/manufacturing/quote-candidates',{
        cookie:staff.cookie,method:'POST',body:{...partnerSpec,...fields}
    })).result;
    assert.equal((await capabilities({})).some(offer=>offer.id===capability),true);
    assert.equal((await capabilities({tolerance_microns:100})).some(offer=>offer.id===capability),false);
    assert.equal((await capabilities({minimum_feature_microns:300})).some(offer=>offer.id===capability),false);

    const quoteEstimate=(await call(path+'/versions/'+extracted+'/estimate',{cookie})).result;
    assert.equal(quoteEstimate.basis,'formula');
    assert.equal(quoteEstimate.option_premium_cents,82);
    assert.deepEqual([quoteEstimate.width_mm,quoteEstimate.height_mm,quoteEstimate.depth_mm],[60,8,35]);
    const manufacturing=(await call(path+'/services',{cookie,method:'POST',body:{kind:'manufacturing'}})).result.id;
    const invitePath='/api/admin/manufacturing/services/'+manufacturing+'/quotes';
    const invite={version:extracted,specification:partnerSpec,offers:[capability],share_model:true,validity_days:7};
    await configureCapability({max_colors:1});
    await call(invitePath,{cookie:staff.cookie,method:'POST',body:invite,status:409});
    await configureCapability({});
    const {result:batch}=await call(invitePath,{cookie:staff.cookie,method:'POST',body:invite});
    const operator=await account();
    await call(partnerRoot+'/accounts',{cookie:staff.cookie,method:'POST',status:204,body:{email:operator.email,enabled:true}});
    const vendorRoot='/api/manufacturing/partner/quotes';
    const inbox=(await call(vendorRoot,{cookie:operator.cookie})).result;
    const invitation=inbox.find(item=>item.request_id===batch.id)??inbox.find(item=>item.specification?.material===material);
    assert.ok(invitation);
    const response=randomUUID();
    await call(vendorRoot+'/'+invitation.id+'/respond',{cookie:operator.cookie,method:'POST',status:204,body:{key:response,terms:{
        unit_cents:500,setup_cents:100,shipping_cents:50,weight_g:50,print_minutes:40,
        completes_at:new Date(Date.now()+86400000*10).toISOString(),
        expires_at:new Date(Date.now()+86400000*5).toISOString(),restrictions:'Fixture multicolor terms'
    }}});
    const adminManufacturing='/api/admin/manufacturing';
    const approveInvitation=status=>call(adminManufacturing+'/invitations/'+invitation.id+'/approve',{
        cookie:staff.cookie,method:'POST',status,body:{response}
    });
    await configureCapability({max_colors:1});
    const ranking=(await call(adminManufacturing+'/quotes/'+batch.id+'/recommend',{cookie:staff.cookie,method:'POST'})).result.ranking;
    assert.equal(ranking.length,0);
    await approveInvitation(409);
    await configureCapability({});
    await approveInvitation(204);
    const approval=JSON.parse(sql("SELECT snapshot FROM manufacturing_approved_quotes WHERE request_id='"+batch.id+"'"));
    assert.equal(approval.capability.max_colors,2);
    assert.deepEqual(approval.specification.additional_colors,[labels[1]]);
    await call(optionRoot+'/profile',{cookie:staff.cookie,method:'POST',status:204,
        body:{...profile,revision:1,material_premium_cents:100}});
    console.log('Multicolor partner capability smoke passed for explicit palette limits, tolerances, feature size and invitations.');
    const quote=(await call(adminRoot+'/services/'+manufacturing+'/quote',{cookie:staff.cookie,method:'POST',
        body:{cents:4200,days:7,note:'Fixture options',version:extracted}})).result.id;
    const stored=sql("SELECT snapshot->'specification'->'manufacturing_options'->>'unit_premium_cents' FROM studio_quotes WHERE id='"+quote+"'");
    assert.equal(stored,'82');
    const frozen=JSON.parse(sql("SELECT snapshot->'manufacturing_estimate' FROM studio_quotes WHERE id='"+quote+"'"));
    assert.equal(frozen.source,'formula');
    assert.equal(frozen.option_premium_cents,82);
    assert.equal(frozen.material.density_mg_per_cm3,1240);
    assert.equal(frozen.model_surface_mm2,2*(60*8+60*35+8*35));

    console.log('Manufacturing options passed for palette validation, separate premiums, partner listings and frozen quotation choices.');
    console.log('Printable text, logos and local model editing passed for private geometry, contour extraction, measured output and review gating.');
    const beforeShell=(await call(path,{cookie})).result;
    const hollowPath=path+'/versions/'+scaled+'/hollow';
    const shell={revision:beforeShell.revision,shell:{thickness_mm:2,opening_diameter_mm:6}};
    await call(hollowPath,{cookie:stranger.cookie,method:'POST',body:shell,status:404});
    await call(hollowPath,{cookie,method:'POST',body:{...shell,shell:{...shell.shell,thickness_mm:4}},status:422});
    const shellPreview=await call(hollowPath,{cookie,method:'POST',body:{...shell,preview_only:true}});
    assert.equal(shellPreview.headers.get('cache-control'),'private, no-store');
    assert.ok(shellPreview.result.startsWith('glTF'));
    assert.equal((await call(path,{cookie})).result.revision,beforeShell.revision);
    const {result:hollow}=await call(hollowPath,{cookie,method:'POST',body:shell});
    await call(hollowPath,{cookie,method:'POST',body:shell,status:409});
    const shellProject=(await call(path,{cookie})).result;
    const hollowVersion=shellProject.versions.find(row=>row.id===hollow.version);
    assert.equal(hollowVersion.parent_id,scaled);
    assert.equal(hollowVersion.review,null);
    assert.equal(hollowVersion.geometry.closed_edges,true);
    assert.deepEqual(hollowVersion.geometry.dimensions,[60,8,35]);
    assert.ok(Math.abs(hollowVersion.geometry.solid_volume-(16800-56*4*31-2*32*9*Math.sin(2*Math.PI/64)))<0.001);
    await approve(hollow.version);
    for(const version of [scaled,hollow.version]){
        const current=(await call(path,{cookie})).result;
        await call(optionPath,{cookie,method:'POST',body:{
            revision:current.revision,version,profile:profile.id,colors:[swatches[0]],finish:'Matte'
        }});
    }
    const estimateFor=async version=>(await call(path+'/versions/'+version+'/estimate',{cookie})).result;
    const [solidEstimate,shellEstimate]=await Promise.all([estimateFor(scaled),estimateFor(hollow.version)]);
    assert.ok(shellEstimate.estimated_weight_g>0);
    assert.notEqual(shellEstimate.estimated_weight_g,solidEstimate.estimated_weight_g);
    console.log('Hollowing passed for private previews, actual cavity volume, review gating and revised weight estimates.');
    return {project,version:scaled,font:fixtureFont,manufacturingVersion:extracted,profile:profile.id,swatches,material,cut,hollow:hollow.version};
}

async function recoveryAccount(user) {
    await call('/api/auth/forgot', { method: 'POST', body: { email: user.email }, status: 202 });
    const message = sql("SELECT body FROM email_outbox WHERE recipient='" + user.email
        + "' AND subject LIKE 'Reset%' ORDER BY created_at DESC LIMIT 1");
    const token = message.match(/#([a-f0-9]{64})\b/)?.[1];
    assert.ok(token);
    await call('/api/auth/reset', { method: 'POST', body: { token, password: user.password }, status: 204 });
    await call('/api/auth/me', { cookie: user.cookie, status: 401 });
    const loggedIn = await call('/api/auth/login', { method: 'POST', body: { email: user.email, password: user.password } });
    user.cookie = loggedIn.headers.get('set-cookie').split(';')[0];
}

async function verifyStaffMfa(staff, buyer) {
    const testMaster = process.env.STUDIO_SMOKE_MFA_KEY;
    if (!testMaster) return;
    const mail = staff.id + '@example.test';
    const secret = randomBytes(20);
    const nonce = randomBytes(12);
    const cipher = createCipheriv('aes-256-gcm', createHash('sha256').update(testMaster).digest(), nonce);
    const encrypted = Buffer.concat([nonce, cipher.update(secret), cipher.final(), cipher.getAuthTag()]);
    sql("UPDATE users SET password_hash=(SELECT password_hash FROM users WHERE id='" + buyer.id
        + "') WHERE id='" + staff.id + "'; INSERT INTO user_mfa(user_id,encrypted_secret,enabled_at) VALUES('"
        + staff.id + "',decode('" + encrypted.toString('hex') + "','hex'),now());");
    const challenge = await call('/api/auth/staff/login', { method: 'POST', body: { email: mail, password: buyer.password } });
    assert.equal(challenge.result.mfa_required, true);
    const counter = Buffer.alloc(8);
    counter.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000)));
    const hash = createHmac('sha1', secret).update(counter).digest();
    const code = String((hash.readUInt32BE(hash[19] & 15) & 0x7fffffff) % 1000000).padStart(6, '0');
    const verified = await call('/api/auth/staff/login', { method: 'POST', body: { email: mail, password: buyer.password, code } });
    staff.cookie = verified.headers.get('set-cookie').split(';')[0];
    await call('/api/auth/staff/login', { method: 'POST', body: { email: mail, password: buyer.password, code }, status: 401 });
}

async function assignedDesignerSmoke(customer,staff,stranger){
    const designers=[staffSession(),staffSession()];
    for(const designer of designers){
        sql("DELETE FROM user_roles WHERE user_id='"+designer.id+"';"
            +"INSERT INTO user_roles(user_id,role_id) SELECT '"+designer.id+"',id FROM roles WHERE name='Studio Designer'");
    }
    const [first,second]=designers;
    const root='/api/studio/designer/assignments';
    const create=async(title)=>(await call('/api/studio/projects',{cookie:customer.cookie,method:'POST',
        body:{title,method:'upload'}})).result;
    const policy='/api/admin/studio/customers/'+customer.id+'/revision-policy';
    await call(policy,{cookie:staff.cookie,method:'POST',status:204,
        body:{included:0,reason:'Verify the additional revision checkout'}});
    const {id:project}=await create('Fixture designer access');
    const path='/api/studio/projects/'+project;
    const upload=async(name,bytes)=>(await call(path+'/files',{cookie:customer.cookie,method:'PUT',file:{name,bytes}})).result;
    const source=await upload('explicit-source.obj',mesh);
    const reference=await upload('shared.png',Buffer.from(logoPng,'base64'));
    const unrelated=await upload('unrelated.png',Buffer.from(logoPng,'base64'));
    const {result:request}=await call(path+'/services',{cookie:customer.cookie,method:'POST',
        body:{kind:'professional',source_version:source.version,reference_id:reference.id,instructions:'Fixture design instructions'}});
    await call(policy,{cookie:staff.cookie,method:'POST',status:204,body:{included:null,reason:'Restore default for later requests'}});
    const endpoint=root+'/'+request.id;
    const staffProject='/api/admin/studio/projects/'+project;
    const assign='/api/admin/studio/services/'+request.id+'/assign';
    const requestAdmin=async()=>(await call(staffProject,{cookie:staff.cookie})).result.requests.find(row=>row.id===request.id);
    const assignTo=async(staff_id,assignment_token,status=204)=>call(assign,{cookie:staff.cookie,method:'POST',
        body:{staff_id,assignment_token,note:'Fixture private assignment note'},status});
    await call(endpoint,{cookie:first.cookie,status:404});
    await call(endpoint,{cookie:customer.cookie,status:401});
    await call(staffProject,{cookie:first.cookie,status:401});
    await call('/api/admin/studio/configuration',{cookie:first.cookie,status:401});
    await call('/api/admin/studio/finance',{cookie:first.cookie,status:401});
    await assignTo(first.id,(await requestAdmin()).assignment_token);
    const details=(await call(endpoint,{cookie:first.cookie})).result;
    assert.deepEqual(details.requirements,{professional_instructions:'Fixture design instructions'});
    assert.equal(details.has_source,true);
    assert.equal(details.has_reference,true);
    assert.equal(details.private_note,undefined);
    assert.equal((await call(root,{cookie:first.cookie})).result.items.some(item=>item.id===request.id),true);
    assert.equal((await call(root,{cookie:second.cookie})).result.items.some(item=>item.id===request.id),false);
    await call(endpoint,{cookie:second.cookie,status:404});
    await call(endpoint+'/assets/source',{cookie:second.cookie,status:404});
    await call(endpoint+'/assets/'+unrelated.id,{cookie:first.cookie,status:404});
    assert.equal((await call(endpoint+'/assets/source',{cookie:first.cookie})).headers.get('content-type'),'model/gltf-binary');
    assert.equal((await call(endpoint+'/assets/reference',{cookie:first.cookie})).headers.get('content-type'),'image/png');
    const revision=(actor,token,previous,status=200,bytes=mesh,final=false)=>{
        const query=new URLSearchParams({assignment_token:token,final_candidate:String(final)});
        if(previous)query.set('previous',previous);
        return call(endpoint+'/revisions?'+query,{cookie:actor.cookie,method:'PUT',status,revisionNote:'Fixture revision',
            file:{name:'revision.obj',bytes}});
    };
    await revision(second,details.assignment_token,null,404);
    await revision(first,details.assignment_token,null,422,Buffer.from('invalid OBJ'));
    const {result:initial}=await revision(first,details.assignment_token,null);
    await revision(first,details.assignment_token,null,409);
    assert.equal((await call(path,{cookie:customer.cookie})).result.active_version,source.version);
    const decisions='/api/studio/services/'+request.id+'/design-revisions/';
    await call(decisions+initial.id+'/decision',{cookie:customer.cookie,method:'POST',status:204,
        body:{decision:'changes',feedback:'Change dimensions.'}});
    assert.equal((await call(endpoint,{cookie:first.cookie})).result.revisions[0].feedback,'Change dimensions.');
    const compete=staff_id=>fetch(new URL(assign,app),{method:'POST',
        headers:{Cookie:staff.cookie,Origin:app.origin,'Content-Type':'application/json'},
        body:JSON.stringify({staff_id,assignment_token:details.assignment_token,note:''})});
    const both=await Promise.all([compete(second.id),compete(null)]);
    assert.deepEqual(both.map(result=>result.status).sort(),[204,409]);
    const successor=await requestAdmin();
    if(!successor.assigned_to){
        await assignTo(first.id,successor.assignment_token);
        await assignTo(second.id,(await requestAdmin()).assignment_token);
    }
    const next=(await call(endpoint,{cookie:second.cookie})).result;
    await call(endpoint,{cookie:first.cookie,status:404});
    await call(endpoint+'/assets/'+initial.id,{cookie:first.cookie,status:404});
    await revision(first,details.assignment_token,initial.id,404);
    await revision(second,details.assignment_token,initial.id,409);
    assert.equal(next.allowance.included,0);
    await revision(second,next.assignment_token,initial.id,409,mesh,true);
    const serviceAdmin='/api/admin/studio/services/'+request.id;
    const adjustments=serviceAdmin+'/revision-adjustments';
    const adjust=(units,unit_cents,status=204)=>call(adjustments,{cookie:staff.cookie,method:'POST',status,
        body:{units,unit_cents,reason:'Fixture design revision terms'}});
    await adjust(1,501);
    assert.equal((await call(endpoint,{cookie:second.cookie})).result.allowance.remaining,1);
    await adjust(-1,null);
    assert.equal((await call(endpoint,{cookie:second.cookie})).result.allowance.remaining,0);
    const {result:extra}=await call(serviceAdmin+'/revision-quotes',{cookie:staff.cookie,method:'POST',
        body:{units:1,days:14,note:'Fixture additional revision'}});
    await adjust(null,999);
    const extraDecision='/api/studio/services/'+request.id+'/revision-quotes/'+extra.id+'/decision';
    await call(extraDecision,{cookie:customer.cookie,method:'POST',status:204,body:{decision:'accepted'}});
    await revision(second,next.assignment_token,initial.id,409,mesh,true);
    const payment='/api/studio/quotes/'+extra.id+'/design';
    const billing=(await call('/api/account/addresses',{cookie:customer.cookie})).result[0].id;
    const {result:review}=await call(payment+'?billing='+billing,{cookie:customer.cookie});
    assert.equal(review.terms.subtotal_cents,501);
    assert.equal(review.terms.total_cents,566);
    const {result:extraOrder}=await call(payment,{cookie:customer.cookie,method:'POST',
        body:{key:randomUUID(),billing,quote_version:review.quote_version}});
    await call('/api/admin/orders/'+extraOrder.id,{cookie:staff.cookie,method:'POST',status:204,body:'confirm_payment'});
    assert.equal((await call(endpoint,{cookie:second.cookie})).result.allowance.remaining,1);
    const {result:final}=await revision(second,next.assignment_token,initial.id,200,mesh,true);
    assert.equal((await call(endpoint,{cookie:second.cookie})).result.allowance.remaining,0);
    console.log('Revision allowance smoke passed for overrides, exceptions, frozen fees and payment-gated consumption.');
    const finalDetails=(await call(endpoint,{cookie:second.cookie})).result;
    const version=finalDetails.revisions[0].version_id;
    await call(decisions+final.id+'/decision',{cookie:customer.cookie,method:'POST',status:404,
        body:{decision:'approved',feedback:''}});
    await call(staffProject+'/versions/'+version+'/review',{cookie:staff.cookie,method:'POST',status:204,
        body:{decision:'approved',note:'Fixture fabrication review'}});
    await call(decisions+final.id+'/decision',{cookie:customer.cookie,method:'POST',status:204,
        body:{decision:'approved',feedback:''}});
    await assignTo(null,next.assignment_token);
    await call(endpoint+'/assets/reference',{cookie:second.cookie,status:404});
    await revision(second,next.assignment_token,final.id,404);
    await call('/api/admin/studio/services/'+request.id+'/design-completion',{cookie:staff.cookie,method:'POST',status:204,
        body:{revision:final.id}});
    const activity=(await call('/api/studio/notifications',{cookie:customer.cookie})).result.filter(item=>item.project_id===project);
    for(const event of ['design_request_received','designer_assigned','designer_reassigned','design_revision','design_revision_approved']){
        assert.ok(activity.some(item=>item.event===event),event);
    }
    const strangerActivity=(await call('/api/studio/notifications',{cookie:stranger.cookie})).result;
    assert.equal(strangerActivity.some(item=>item.project_id===project),false);
    console.log('Assigned designer smoke passed for scoped assets, uploads, stale assignments, and review.');
    const conversion='/api/studio/services/'+request.id+'/design-digital';
    const authorize='/api/admin/studio/services/'+request.id+'/design-digital';
    const postRights=(url,actor,rights_confirmed,status)=>call(url,{cookie:actor.cookie,method:'POST',body:{rights_confirmed},status});
    await postRights(conversion,customer,false,400);
    await postRights(authorize,staff,true,404);
    await postRights(authorize,second,true,401);
    await postRights(conversion,customer,true,204);
    await postRights(authorize,staff,true,409);
    const policyPath=staffProject.replace('/projects/'+project,'/versions/'+version)+'/digital';
    await call(policyPath,{cookie:staff.cookie,method:'POST',status:204,body:{
        enabled:true,price_cents:800,license:'personal',license_terms:'Private fixture licence',max_downloads:1,entitlement_days:30
    }});
    await call('/api/studio/projects/'+project+'/versions/'+version+'/export/glb',{cookie:customer.cookie,status:404});
    const checkout='/api/studio/versions/'+version+'/digital';
    await call(checkout+'?billing='+billing,{cookie:customer.cookie,status:404});
    await postRights(authorize,staff,false,400);
    await Promise.all([postRights(authorize,staff,true,204),postRights(authorize,staff,true,204)]);
    const {result:digital}=await call(checkout+'?billing='+billing,{cookie:customer.cookie});
    assert.equal(digital.quote.offer.price_cents,800);
    const {result:digitalOrder}=await call(checkout,{cookie:customer.cookie,method:'POST',
        body:{key:randomUUID(),billing,quote_version:digital.quote_version}});
    const filePath='/api/studio/digital/downloads/'+digitalOrder.id;
    await call(filePath,{cookie:customer.cookie,method:'POST',status:404,body:{}});
    await call('/api/admin/orders/'+digitalOrder.id,{cookie:staff.cookie,method:'POST',status:204,body:'confirm_payment'});
    await call(filePath,{cookie:second.cookie,method:'POST',status:401,body:{}});
    await call(filePath,{cookie:stranger.cookie,method:'POST',status:404,body:{}});
    const response=await fetch(new URL(filePath,app),{method:'POST',
        headers:{Cookie:customer.cookie,Origin:app.origin,'Content-Type':'application/json'},body:'{}'});
    assert.equal(response.status,200);
    const bytes=Buffer.from(await response.arrayBuffer());
    assert.equal(bytes.toString('hex'),sql("SELECT encode(f.contents,'hex') FROM studio_versions v JOIN studio_files f ON f.id=v.file_id WHERE v.id='"+version+"'"));
    await call(filePath,{cookie:customer.cookie,method:'POST',status:404,body:{}});
    await call(policyPath.replace('/digital','/publication'),{cookie:staff.cookie,method:'POST',status:409,
        body:{title:'Fixture private design',description:'',published:true,revision:0,rights_confirmed:true}});
    console.log('Professional digital conversion smoke passed for rights, private eligibility, payment and exact approved bytes.');
    if(process.env.STUDIO_SMOKE_BROWSER){
        const browser=await create('Fixture designer workspace');
        const {result:service}=await call('/api/studio/projects/'+browser.id+'/services',{cookie:customer.cookie,method:'POST',
            body:{kind:'professional'}});
        await call('/api/admin/studio/services/'+service.id+'/assign',{cookie:staff.cookie,method:'POST',status:204,
            body:{staff_id:second.id,note:''}});
        return {account:second};
    }
}

async function mixedCollectionSmoke(admin,listingId,stockItem) {
    const combined='/api/checkout/unified/';
    const pickupBuyer=await account();
    const pickupBilling=(await call('/api/account/addresses',{cookie:pickupBuyer.cookie,method:'POST',body:{
        label:'Pickup billing',recipient:'Pickup buyer',line1:'3 Test Street',city:'Toronto',province:'ON',postal_code:'M5V 1A1',
    }})).result.id;
    const pickupStock=randomUUID();
    sql("INSERT INTO catalog_products(id,category_id,name,slug,description,sku,price_cents,stock,made_to_order,published,material,color,height_mm,width_mm,depth_mm,weight_g) SELECT '"
        +pickupStock+"',category_id,'Digital pickup fixture','"+pickupStock+"','','"+pickupStock+"',1200,1,false,true,'PLA','Blue',120,50,80,100 FROM catalog_products WHERE id='"+stockItem+"'");
    await call('/api/cart/items/'+pickupStock,{cookie:pickupBuyer.cookie,method:'PUT',body:{quantity:1},status:204});
    await call('/api/cart/offers/public_digital/'+listingId,{cookie:pickupBuyer.cookie,method:'PUT',body:{saved:true},status:204});
    const digitalPickup={include_cart:true,offers:[{kind:'public_digital',source_id:listingId}],billing:pickupBilling};
    await call(combined+'review',{cookie:pickupBuyer.cookie,method:'POST',body:{...digitalPickup,billing:null},status:400});
    const digitalPickupQuote=(await call(combined+'review',{cookie:pickupBuyer.cookie,method:'POST',body:digitalPickup})).result;
    assert.equal(digitalPickupQuote.subtotal_cents,3200);
    assert.equal(digitalPickupQuote.shipping_cents,0);
    const pickupInput={choice:digitalPickup,key:randomUUID(),quote_version:digitalPickupQuote.quote_version};
    const pickupConfirmed=(await call(combined+'confirm',{cookie:pickupBuyer.cookie,method:'POST',body:pickupInput})).result.id;
    assert.equal((await call(combined+'confirm',{cookie:pickupBuyer.cookie,method:'POST',body:pickupInput})).result.id,pickupConfirmed);
    const pickupOrder=(await call('/api/orders/'+pickupConfirmed,{cookie:pickupBuyer.cookie})).result;
    assert.equal(pickupOrder.delivery_method,'collection');
    assert.equal(pickupOrder.checkout_tax_evidence.shipping_tax_cents,0);
    assert.equal(pickupOrder.checkout_tax_evidence.digital_lines_tax_cents,260);
    assert.equal(pickupOrder.tax_cents,260+pickupOrder.checkout_tax_evidence.physical_lines_tax_cents);
    const pickupDigitalLine=pickupOrder.items.find(row=>row.origin==='studio_digital');
    const pickupDownload='/api/studio/digital/downloads/lines/'+pickupDigitalLine.id;
    await call(pickupDownload,{cookie:pickupBuyer.cookie,method:'POST',status:404});
    await call('/api/admin/orders/'+pickupConfirmed,{cookie:admin,method:'POST',body:'confirm_payment',status:204});
    await call(pickupDownload,{cookie:pickupBuyer.cookie,method:'POST'});
    console.log('Mixed collection passed for separate tax, zero freight, order replay and payment-gated downloads.');
}

async function runMixedCollectionFixture(listingId) {
    assert.match(listingId,/^[0-9a-f-]{36}$/i);
    const source=sql('SELECT id FROM catalog_products ORDER BY id LIMIT 1');
    assert.match(source,/^[0-9a-f-]{36}$/i);
    const published=sql("SELECT published FROM studio_public_listings WHERE id='"+listingId+"'");
    assert.ok(['t','f'].includes(published));
    if (published==='f') sql("UPDATE studio_public_listings SET published=true WHERE id='"+listingId+"'");
    try {
        await mixedCollectionSmoke(staffSession().cookie,listingId,source);
    } finally {
        if (published==='f') sql("UPDATE studio_public_listings SET published=false WHERE id='"+listingId+"'");
    }
}

async function main() {
    await call('/api/ready', { status: 204 });
    await call('/studio/');
    await call('/admin/studio/');
    await call('/api/studio', { status: 401 });
    const customer = await account();
    const stranger = await account();
    const staff = staffSession();
    await recoveryAccount(stranger);
    await verifyStaffMfa(staff, customer);
    const cookie = customer.cookie;
    const admin = staff.cookie;
    const { result: options } = await call('/api/studio', { cookie });
    assert.equal(options.free, 1);
    assert.equal(options.openai, false);
    assert.equal(options.tripo, false);
    await call('/api/admin/studio/finance', { cookie, status: 401 });
    const configured = await call('/api/admin/studio/configuration', { cookie: admin });
    const policy = configured.result.settings;
    await call('/api/admin/studio/configuration', { cookie: admin, method: 'POST', status: 204, body: {
        ...policy, additional_safety_terms: 'offlimits smoke fixture',
    } });
    await call('/api/studio/preferences', { cookie, method:'POST', status:204,
        body:{completion_email:false,failure_email:true} });
    assert.equal((await call('/api/studio/preferences',{cookie})).result.completion_email,false);
    if (process.env.STUDIO_SMOKE_MFA_KEY) {
        const key = 'inert-smoke-openai-fixture';
        const credentialPath = '/api/admin/studio/providers/openai/credential';
        await call(credentialPath,{cookie:admin,method:'POST',status:204,body:{key,password:customer.password}});
        const masked=await call('/api/admin/studio/configuration',{cookie:admin});
        assert.ok(!JSON.stringify(masked.result).includes(key));
        assert.equal(masked.result.providers.find(p=>p.name==='openai').credential_configured,true);
        await call(credentialPath,{cookie:admin,method:'POST',status:204,body:{key:null,password:customer.password}});
    }
    const { result: created } = await call('/api/studio/projects', { cookie, method: 'POST',
        body: { title: 'Desk tray smoke', method: 'upload' } });
    const path = '/api/studio/projects/' + created.id;
    await call(path, { cookie: stranger.cookie, status: 404 });
    await call(path, { cookie, method: 'PUT', status: 403, origin: 'http://127.0.0.1:1',
        body: { title: 'Invalid origin', revision: 1, specification: {} } });
    await call(path, { cookie, method: 'PUT', status: 204, body: {
        title: 'Desk tray smoke', revision: 1, specification: {
            product_name: 'Desk tray', material: 'PLA Test', height_mm: 80, width_mm: 100, depth_mm: 70, quantity: 2,
        },
    } });
    await call(path + '/conversation',{cookie,method:'POST',status:422,body:{
        id:randomUUID(),revision:2,text:'offlimits smoke fixture',references:[]
    }});
    await call(path + '/files', { cookie, method: 'PUT', status: 422, file: { name: '../unsafe.obj', bytes: mesh } });
    await call(path + '/files', { cookie, method: 'PUT', status: 422, file: { name: 'invalid.png', bytes: mesh } });
    const { result: upload } = await call(path + '/files', { cookie, method: 'PUT', file: { name: 'tray.obj', bytes: mesh } });
    await call(path + '/files/' + upload.id, { cookie: stranger.cookie, status: 404 });
    await call(path + '/files/' + upload.id, { cookie });
    const {result:professional}=await call(path + '/services', { cookie, method: 'POST', body: { kind: 'professional' } });
    await call(path + '/message', { cookie, method: 'POST', status: 204, body: { body: 'Can a designer check the fit?' } });
    await call('/api/admin/studio/projects/' + created.id + '/message', { cookie: admin, method: 'POST', status: 204,
        body: { body: 'We can check the fit before printing.' } });
    await call('/api/admin/studio/projects/' + created.id + '/versions/' + upload.version + '/review',
        { cookie: admin, method: 'POST', status: 204, body: { decision: 'approved', note: 'Approved local fixture.' } });
    await call('/api/admin/studio/materials', { cookie: admin, method: 'POST', status: 204, body: {
        name: 'PLA Test', enabled: true, density_mg_per_cm3: 1240, cents_per_kg: 2500, speed_mm3_per_minute: 750,
        printer_cents_hour: 250, labor_cents: 100, setup_cents: 200, shell_microns: 800, infill_percent: 20,
        support_percent: 5, waste_percent: 5, margin_basis_points: 2000, minimum_cents: 550,
        printer_width_mm: 250, printer_height_mm: 250, printer_depth_mm: 250,
    } });
    const { result: estimate } = await call(path + '/versions/' + upload.version + '/estimate', { cookie });
    assert.ok(estimate.total_cents >= 550);
    assert.ok(estimate.estimated_weight_g > 0);
    const visibilityPath = '/api/admin/studio/customers/' + customer.id;
    const estimatePath = path + '/versions/' + upload.version + '/estimate';
    const visibility = { free_allowance: null, daily_micros: null, suspended: false, reason: 'Fixture pricing visibility' };
    await call(visibilityPath,{cookie,method:'POST',body:{...visibility,pricing_visibility:'total'},status:401});
    await call(visibilityPath,{cookie:admin,method:'POST',body:{...visibility,pricing_visibility:'private_costs'},status:400});
    await call(visibilityPath,{cookie:admin,method:'POST',body:{...visibility,pricing_visibility:'total'},status:204});
    const totalOnly=(await call(estimatePath,{cookie})).result;
    assert.deepEqual(Object.keys(totalOnly).sort(),['currency','quantity','total_cents']);
    assert.equal(totalOnly.total_cents,estimate.total_cents);
    assert.equal((await call('/api/studio',{cookie})).result.pricing,'total');
    await call(visibilityPath,{cookie:admin,method:'POST',body:visibility,status:204});
    assert.equal((await call(visibilityPath,{cookie:admin})).result.pricing_visibility,'total');
    await call(visibilityPath,{cookie:admin,method:'POST',body:{...visibility,pricing_visibility:'detailed'},status:204});
    const detailed=(await call(estimatePath,{cookie})).result;
    assert.ok(detailed.material_consumption_g>0);
    assert.equal(Object.hasOwn(detailed,'partner_cost_cents'),false);
    assert.equal(Object.hasOwn(detailed,'margin_cents'),false);
    await call(visibilityPath,{cookie:admin,method:'POST',body:{...visibility,pricing_visibility:null},status:204});
    assert.deepEqual((await call(estimatePath,{cookie})).result,estimate);
    console.log('Customer pricing visibility smoke passed for scoped overrides, legacy saves, and private costs.');
    const { result: scaled } = await call(path + '/versions/' + upload.version + '/resize', {
        cookie, method: 'POST', body: { width_mm: 102, height_mm: 80, depth_mm: 70 },
    });
    assert.notEqual(scaled.version, upload.version);
    await call(path + '/versions/' + upload.version + '/restore', { cookie, method: 'POST', status: 204 });
    const { result: afterRestore } = await call(path, { cookie });
    const namedVersion=afterRestore.versions.find(row=>row.id===upload.version);
    const metadata=path+'/versions/'+upload.version+'/metadata';
    const rename={revision:namedVersion.metadata_revision,name:'Original fixture model',description:'First reviewed geometry'};
    await call(metadata,{cookie:stranger.cookie,method:'PATCH',body:rename,status:404});
    const beforeBytes=sql("SELECT md5(contents) FROM studio_files WHERE id='"+namedVersion.file_id+"'");
    const requestName=name=>fetch(new URL(metadata,app),{method:'PATCH',
        headers:{Cookie:cookie,Origin:app.origin,'Content-Type':'application/json'},body:JSON.stringify({...rename,name})});
    const racing=await Promise.all([requestName(rename.name),requestName('Fixture source model')]);
    assert.deepEqual(racing.map(reply=>reply.status).sort(),[200,409]);
    const {result:renamed}=await call(path,{cookie});
    const updatedVersion=renamed.versions.find(row=>row.id===upload.version);
    assert.ok([rename.name,'Fixture source model'].includes(updatedVersion.display_name));
    assert.equal(updatedVersion.metadata_revision,namedVersion.metadata_revision+1);
    assert.equal(updatedVersion.description,rename.description);
    assert.equal(renamed.revision,afterRestore.revision);
    assert.deepEqual(updatedVersion.geometry,namedVersion.geometry);
    assert.deepEqual(updatedVersion.review,namedVersion.review);
    assert.equal(sql("SELECT md5(contents) FROM studio_files WHERE id='"+namedVersion.file_id+"'"),beforeBytes);
    await call(path+'/versions/'+upload.version+'/restore',{cookie,method:'POST',status:409,
        body:{revision:renamed.revision-1}});
    console.log('Version metadata passed for scoped updates, concurrent edits, stale restoration and preserved geometry.');

    const unusedVersion = afterRestore.versions.find(version => version.id === scaled.version);
    assert.equal(unusedVersion.can_delete, true);
    await call(path + '/versions/' + scaled.version, { cookie: stranger.cookie, method: 'DELETE', status: 404 });
    await call(path + '/versions/' + upload.version, { cookie, method: 'DELETE', status: 409 });
    await call(path + '/versions/' + scaled.version, { cookie, method: 'DELETE', status: 204 });
    assert.equal(sql("SELECT count(*) FROM studio_files WHERE id='" + unusedVersion.file_id + "'"), '0');
    const dimensioned=(await call(path+'/versions/'+upload.version+'/resize',{
        cookie,method:'POST',body:{width_mm:100,height_mm:100,depth_mm:80},
    })).result;
    await call('/api/admin/studio/projects/'+created.id+'/versions/'+dimensioned.version+'/review',{
        cookie:admin,method:'POST',status:204,body:{decision:'approved',note:'Approved millimetre fixture.',approved_weight_g:55},
    });
    async function designRevisionsSmoke(){
        const service='/api/studio/services/'+professional.id;
        const adminService='/api/admin/studio/services/'+professional.id;
        const revisions=service+'/design-revisions';
        const publish=(body,status=200)=>call(adminService+'/design-revisions',{cookie:admin,method:'POST',body,status});
        const decide=(id,body,status=204)=>call(revisions+'/'+id+'/decision',{cookie,method:'POST',body,status});
        const finish=(revision,status=204)=>call(adminService+'/design-completion',{cookie:admin,method:'POST',body:{revision},status});
        const first={previous:null,version:upload.version,note:'Fixture initial design',final_candidate:false};
        const {result:initial}=await publish(first);
        assert.equal(initial.number,1);
        await publish(first,409);
        await call(revisions,{cookie:stranger.cookie,status:404});
        const preview=revisions+'/'+initial.id+'/preview';
        await call(preview,{cookie:stranger.cookie,status:404});
        assert.equal((await call(preview,{cookie})).headers.get('content-type'),'model/gltf-binary');
        await decide(initial.id,{decision:'rejected',feedback:''},400);
        await decide(initial.id,{decision:'rejected',feedback:'Use the agreed dimensions.'});
        const candidate={previous:initial.id,version:dimensioned.version,note:'Fixture final design',final_candidate:true};
        const {result:final}=await publish(candidate);
        assert.equal(final.number,2);
        await finish(final.id,409);
        await decide(initial.id,{decision:'approved',feedback:''},409);
        await decide(final.id,{decision:'approved',feedback:''});
        await finish(final.id);
        await finish(final.id);
        assert.equal((await call(revisions,{cookie})).result.completion.version,dimensioned.version);
        await publish({...candidate,previous:final.id},409);
        const convert=()=>call(service+'/design-manufacturing',{cookie,method:'POST'});
        const [conversion,retry]=await Promise.all([convert(),convert()]);
        assert.equal(conversion.result.id,retry.result.id);
        console.log('Professional revision smoke passed for private previews, rejection, stale decisions, completion and conversion.');
    }
    const { result: request } = await call(path + '/services', { cookie, method: 'POST', body: { kind: 'manufacturing' } });
    const {partner,offer,otherPartner}=await partnerSmoke(customer,staff);
    const approval=await partnerQuoteSmoke(customer,staff,partner,otherPartner,offer,request.id,dimensioned.version);
    const quote=await partnerRetailSmoke(staff,request.id,approval,offer);
    const manufacturingDocument = await quotationDocumentSmoke(quote.id, customer, stranger);
    assert.equal(manufacturingDocument.amount_cents, 3520);
    console.log('Quotation PDF smoke passed for concurrent issuance, owner isolation and private cost exclusion.');
    await call('/api/studio/quotes/' + quote.id + '/decision', { cookie, method: 'POST', status: 204, body: { decision: 'accepted' } });
    await call('/api/admin/commerce/collection', { cookie: admin, method: 'POST', status: 204, body: {
        enabled: true, tax_basis_points: 500, location: 'Test collection location', instructions: 'Test only', hold_hours: 24,
    } });
    const checkout = '/api/studio/quotes/' + quote.id + '/collection';
    const {result: retail}=await call(checkout,{cookie});
    assert.equal(retail.total_cents,3696);
    const promo={id:randomUUID(),code:'PRINT-'+randomUUID().slice(0,8),enabled:true,kind:'fixed',amount:900,
        scopes:['manufacturing'],max_per_customer:1,max_uses:1,membership_stack:false};
    const configure=body=>call('/api/admin/promotions',{cookie:admin,method:'POST',status:204,body});
    await configure(promo);
    const review=async()=>(await call(checkout+'?'+new URLSearchParams({promo_code:promo.code}),{cookie})).result;
    const capped=await review();
    assert.equal(capped.promotion.discount_cents,320);
    assert.equal(capped.subtotal_cents,3200);
    await configure({...promo,amount:101});
    const receipt=await review();
    assert.equal(receipt.promotion.discount_cents,101);
    assert.equal(receipt.subtotal_cents,3419);
    assert.equal(receipt.tax_cents,171);
    assert.equal(receipt.total_cents,3590);
    await call(checkout,{cookie,method:'POST',status:409,body:{revision:receipt.revision,
        total_cents:receipt.total_cents,promo_code:promo.code,promotion_version:capped.promotion_version}});
    const visibleQuote=(await call(path,{cookie})).result.requests.find(row=>row.id===request.id).quote;
    assert.equal(visibleQuote.quantity,2);
    assert.equal(visibleQuote.approved_weight_g,55);
    const modelReview='/api/admin/studio/projects/'+created.id+'/versions/'+dimensioned.version+'/review';
    await call(modelReview,{cookie:admin,method:'POST',status:400,
        body:{decision:'rejected',note:'A rejected review cannot approve a weight.',approved_weight_g:60}});
    await call(modelReview,{cookie:admin,method:'POST',status:204,
        body:{decision:'approved',note:'Revised approved weight.',approved_weight_g:60}});
    const afterWeight=(await call(path,{cookie})).result;
    assert.equal(afterWeight.versions.find(version=>version.id===dimensioned.version).review.approved_weight_g,60);
    assert.equal(afterWeight.requests.find(row=>row.id===request.id).quote.approved_weight_g,55);
    assert.equal(visibleQuote.partner_quote,undefined);
    const body = { revision: receipt.revision, total_cents: receipt.total_cents,
        promo_code:promo.code,promotion_version:receipt.promotion_version };
    const { result: order } = await call(checkout, { cookie, method: 'POST', body });
    const { result: retry } = await call(checkout, { cookie, method: 'POST', body });
    assert.equal(order.id, retry.id);
    const { result: existing } = await call('/api/orders/' + order.id, { cookie });
    assert.equal(existing.items[0].origin, 'studio_model');
    assert.equal(existing.items[0].unit_cents,3419);
    assert.equal(sql("SELECT amount_cents FROM studio_quotes WHERE id='"+quote.id+"'"),'3520');
    assert.equal(sql("SELECT count(*) FROM commerce_promotion_redemptions WHERE order_id='"+order.id+"'"),'1');
    console.log('Studio manufacturing promotion smoke passed for the frozen floor, exact tax, stale reviews and one redemption.');
    await stripeWebhookSmoke(customer,stranger,staff,order.id);
    await call('/api/orders/' + order.id, { cookie: stranger.cookie, status: 404 });
    const quotationNotices=(await call('/api/studio/notifications',{cookie})).result;
    assert.equal(quotationNotices.filter(item=>item.project_id===created.id&&item.event==='manufacturing_quote_accepted').length,1);
    const projectOrder=(await call(path,{cookie})).result.orders.find(item=>item.id===order.id);
    assert.equal(projectOrder.kind,'manufacturing');
    assert.equal(projectOrder.total_cents,existing.total_cents);
    assert.deepEqual(Object.keys(projectOrder).sort(),['created_at','currency','id','kind','production','status','total_cents']);
    await call(path,{cookie:stranger.cookie,status:404});
    const { result: ledger } = await call('/api/studio', { cookie });
    assert.equal(ledger.free, 1);
    await call('/api/admin/studio/customers/' + customer.id, { cookie: admin, method: 'POST', status: 204,
        body: { free_allowance: 25, daily_micros: null, suspended: false, reason: 'Local acceptance test' } });
    await call('/api/admin/studio/customers/' + customer.id + '/grants', { cookie: admin, method: 'POST', status: 204,
        body: { amount: 2, expires_days: 1, reason: 'Local acceptance test' } });
    const { result: credited } = await call('/api/studio', { cookie });
    assert.equal(credited.free, 25);
    assert.equal(credited.granted, 2);
    const product = randomUUID();
    const category = randomUUID();
    const sku = 'STUDIO-' + product;
    const model = sql("SELECT encode(contents,'hex') FROM studio_files WHERE id='" + upload.id + "'");
    sql("INSERT INTO catalog_categories(id,name) VALUES('" + category + "','Fixture " + category + "');"
        + "INSERT INTO catalog_products(id,category_id,name,slug,description,sku,price_cents,stock,made_to_order,published,"
        + "material,color,height_mm,width_mm,depth_mm,weight_g) VALUES('" + product + "','" + category
        + "','Fixture phone stand','" + product + "','','" + sku + "',2300,0,true,true,'PLA','Blue',120,50,80,100);"
        + "INSERT INTO catalog_customization_rules(product_id,enabled,base_print_minutes,studio_enabled,min_scale_percent,max_scale_percent,surcharge_cents,max_quantity) VALUES('"
        + product + "',true,60,true,75,150,0,10);"
        + "INSERT INTO catalog_preview_models(product_id,contents) VALUES('" + product + "',decode('" + model + "','hex'));");
    const { result: advanced } = await call('/api/studio/projects', { cookie, method: 'POST', body: {
        title: 'Advanced catalog modification', method: 'catalog', product
    } });
    const { result: source } = await call('/api/studio/projects/' + advanced.id, { cookie });
    assert.equal(source.catalog_product, product);
    assert.equal(source.catalog.has_preview, true);
    assert.equal(source.specification.height_mm, 120);
    await call('/api/catalog/previews/' + product);
    await call('/api/studio/projects/' + advanced.id + '/services', { cookie, method: 'POST', body: { kind: 'professional' } });
    assert.equal(sql("SELECT height_mm FROM catalog_products WHERE id='" + product + "'"), '120');
    assert.equal((await call('/api/studio', { cookie })).result.free, 25);

    const customizationId=randomUUID();
    await call('/api/catalog/customization/'+product+'/requests/'+customizationId,{cookie,method:'POST',status:204,
        body:{scale_percent:100,quantity:3}});
    await call('/api/admin/customization/requests/'+customer.id+'/'+customizationId,{cookie:admin,method:'POST',status:204,
        body:{quoted_cents:1000,note:'Fixture customized batch',validity_days:14}});
    const catalogQuote='/api/customization/requests/'+customizationId+'/collection';
    await call(catalogQuote,{cookie:stranger.cookie,status:404});
    const catalogReview=(await call(catalogQuote,{cookie})).result;
    assert.equal(catalogReview.total_cents,1050);
    const customCode={id:randomUUID(),code:'CUSTOM-'+randomUUID().slice(0,8),enabled:true,kind:'fixed',amount:101,
        scopes:['customized'],max_per_customer:1,membership_stack:false};
    await call('/api/admin/promotions',{cookie:admin,method:'POST',body:customCode,status:204});
    const discounted=(await call(catalogQuote+'?'+new URLSearchParams({promo_code:customCode.code}),{cookie})).result;
    assert.equal(discounted.subtotal_cents,899);
    assert.equal(discounted.tax_cents,45);
    const acceptance={revision:discounted.revision,quote_version:discounted.quote_version,total_cents:discounted.total_cents,
        promo_code:customCode.code,promotion_version:discounted.promotion_version};
    await call(catalogQuote,{cookie,method:'POST',body:{...acceptance,promotion_version:null},status:409});
    const customOrder=(await call(catalogQuote,{cookie,method:'POST',body:acceptance})).result;
    assert.equal((await call(catalogQuote,{cookie,method:'POST',body:acceptance})).result.id,customOrder.id);
    const ordered=(await call('/api/orders/'+customOrder.id,{cookie})).result;
    assert.equal(ordered.total_cents,944);
    assert.equal(ordered.items.reduce((sum,row)=>sum+row.quantity*row.unit_cents,0),899);
    assert.equal(ordered.items[0].origin,'catalog_customized');
    assert.equal((await call('/api/studio',{cookie})).result.free,25);
    const shippingAddress=await canadianDelivery(customer,stranger,staff,product);
    const deliver='/api/checkout/delivery/quote';
    const deliverQuote=async (source,subtotal,quantity)=>{
        const selection={shipping:shippingAddress,...source};
        const path=deliver+'?'+new URLSearchParams(selection);
        await call(path,{cookie:stranger.cookie,status:404});
        const {quote,quote_version}=(await call(path,{cookie})).result;
        assert.equal(quote.subtotal_cents,subtotal);
        assert.equal(quote.packages[0].quantity,quantity);
        assert.equal(quote.shipping_cents,923*(quantity+Number(Boolean(source.include_cart))));
        assert.equal(quote.tax_cents,Math.floor(((subtotal+quote.shipping_cents)*1300+5000)/10000));
        const data={...selection,key:randomUUID(),quote_version};
        await call(deliver,{cookie,method:'POST',body:{...data,quote_version:'stale'},status:409});
        if (source.include_cart) {
            await call('/api/cart/items/'+stockItem,{cookie,method:'PUT',body:{quantity:2},status:204});
            await call(deliver,{cookie,method:'POST',body:data,status:409});
            await call('/api/cart/items/'+stockItem,{cookie,method:'PUT',body:{quantity:1},status:204});
        }
        const confirm=key=>call(deliver,{cookie,method:'POST',body:{...data,key}});
        const [first,second,retry]=await Promise.all([confirm(data.key),confirm(randomUUID()),confirm(data.key)]);
        assert.equal(first.result.id,second.result.id);
        assert.equal(first.result.id,retry.result.id);
        if (source.include_cart) await call(deliver,{cookie,method:'POST',body:{...data,include_cart:false},status:409});
        const placed=(await call('/api/orders/'+first.result.id,{cookie})).result;
        assert.equal(placed.total_cents,quote.total_cents);
        assert.equal(placed.items.reduce((sum,item)=>sum+item.unit_cents*item.quantity,0),subtotal);
        assert.ok(placed.items.every(item=>item.id));
        const quoteLines=placed.items.filter(item=>item.quote_purchase_id);
        assert.ok(quoteLines.length);
        assert.equal(new Set(quoteLines.map(item=>item.quote_purchase_id)).size,1);
        assert.equal(new Set(placed.items.map(item=>item.id)).size,placed.items.length);
        return placed;
    };
    const customDelivery=randomUUID();
    await call('/api/catalog/customization/'+product+'/requests/'+customDelivery,{cookie,method:'POST',status:204,
        body:{scale_percent:100,quantity:3}});
    await call('/api/admin/customization/requests/'+customer.id+'/'+customDelivery,{cookie:admin,method:'POST',status:204,
        body:{quoted_cents:1001,note:'Fixture delivery quote',validity_days:14}});
    const customSaved='/api/cart/offers/customization/'+customDelivery;
    await call(customSaved,{cookie:stranger.cookie,method:'PUT',body:{saved:true},status:404});
    await Promise.all(Array.from({length:2},()=>call(customSaved,{cookie,method:'PUT',body:{saved:true},status:204})));
    assert.deepEqual((await call('/api/cart',{cookie})).result.saved_offers.filter(row=>row.source_id===customDelivery),
        [{kind:'customization',source_id:customDelivery}]);
    await call(customSaved,{cookie:stranger.cookie,method:'PUT',body:{saved:false},status:204});
    assert.equal((await call('/api/cart',{cookie})).result.saved_offers.some(row=>row.source_id===customDelivery),true);
    await deliverQuote({customization:customDelivery},1001,3);
    assert.equal((await call('/api/cart',{cookie})).result.saved_offers.some(row=>row.source_id===customDelivery),false);
    await call(customSaved,{cookie,method:'PUT',body:{saved:true},status:409});
    const shippingRequest=(await call(path+'/services',{cookie,method:'POST',body:{kind:'manufacturing'}})).result;
    const shippingQuote=(await call('/api/admin/studio/services/'+shippingRequest.id+'/quote',{cookie:admin,method:'POST',
        body:{cents:2500,days:14,note:'Fixture shipment',version:dimensioned.version}})).result;
    await call('/api/studio/quotes/'+shippingQuote.id+'/decision',{cookie,method:'POST',status:204,body:{decision:'accepted'}});
    await call('/api/cart/offers/manufacturing/'+shippingQuote.id,{cookie,method:'PUT',body:{saved:true},status:204});
    const stockItem=randomUUID();
    sql("INSERT INTO catalog_products(id,category_id,name,slug,description,sku,price_cents,stock,made_to_order,published,material,color,height_mm,width_mm,depth_mm,weight_g) VALUES('"
        +stockItem+"','"+category+"','Fixture finished stock','"+stockItem+"','','"+stockItem+"',1200,2,false,true,'PLA','Blue',120,50,80,100)");
    await call('/api/cart/items/'+stockItem,{cookie,method:'PUT',body:{quantity:1},status:204});
    const combined=await deliverQuote({manufacturing:shippingQuote.id,include_cart:true},3700,2);
    const studioLine=combined.items.find(item=>item.origin==='studio_model');
    assert.equal(studioLine.specification.manufacturing_quantity,2);
    assert.equal(studioLine.specification.specification.quantity,2);
    assert.equal(sql("SELECT snapshot->'manufacturing_estimate'->>'quantity' FROM studio_quotes WHERE id='"+shippingQuote.id+"'"),'2');
    assert.equal((await call('/api/cart',{cookie})).result.saved_offers.some(row=>row.source_id===shippingQuote.id),false);
    assert.deepEqual(combined.items.map(item=>item.origin).sort(),['catalog_product','studio_model']);
    assert.equal(sql("SELECT stock FROM catalog_products WHERE id='"+stockItem+"'"),'1');
    assert.equal((await call('/api/cart',{cookie})).result.items.length,0);
    await call('/api/orders/'+combined.id+'/cancel',{cookie,method:'POST',status:204});
    assert.equal(sql("SELECT stock FROM catalog_products WHERE id='"+stockItem+"'"),'2');
    console.log('Quoted delivery passed for customer isolation, stale reviews, exact amounts and concurrent retries.');
    await paidCredits(customer,stranger,staff);
    await call('/api/admin/studio/services/'+professional.id+'/assign',{cookie:admin,method:'POST',status:204,
        body:{staff_id:staff.id,note:'Fixture assignment'}});
    await studioServiceSales(customer,stranger,staff,professional.id,created.id,upload.version,upload.id,product,stockItem);
    await designRevisionsSmoke();
    const designerFixture=await assignedDesignerSmoke(customer,staff,stranger);
    await membershipSmoke(customer,stranger,staff,product);
    await subscriptionSmoke(stranger,staff,customer);
    await assistantSettingsSmoke(customer,staff);
    await promotionSmoke(customer,stranger,staff,product);
    await stackedPromotionSmoke(customer,staff,product);
    const manufacturingOrder=await manufacturingSmoke(customer,staff,product,offer);
    await splitShipmentSmoke(customer,staff,product,offer,partner,shippingAddress);
    await multiPartnerAllocationSmoke(customer,staff,product,offer,otherPartner,shippingAddress);
    const portalRun=process.env.RAVAN_STRIPE_WEBHOOK_SECRET
        ? await portalSmoke(customer,stranger,staff,partner,otherPartner,order.id,created.id,upload.id,offer)
        : null;
    {
        const retail = '/api/admin/catalog/products/'+product+'/pricing';
        const settings = { revision:0,base_cents:1000,reason:'Fixture pricing',
            policy:{method:'margin',rate_basis_points:2000,payment_basis_points:0,payment_fixed_cents:0,
                packaging_cents:50,overhead_cents:50,minimum_cents:1200,membership_discount:false} };
        const savePrice = (path,body,status=200,session=admin) => call(path,{method:'POST',cookie:session,body,status});
        await savePrice(retail,settings,401,cookie);
        await savePrice(retail,{...settings,override_cents:1199},400);
        const savedPrice = (await savePrice(retail,settings)).result;
        assert.deepEqual(savedPrice,{revision:1,retail_cents:1375,floor_cents:1200});
        await savePrice(retail,settings,409);
        const variant = randomUUID();
        sql("INSERT INTO catalog_product_variants(id,product_id,name,sku,stock) VALUES('"+variant+"','"+product+"','Fixture','"+variant+"',0)");
        await savePrice(retail+'?variant='+variant,{...settings,override_cents:1500});
        const priced = (await call('/api/catalog/products/'+product)).result;
        assert.equal(priced.price_cents,1375);
        assert.equal(priced.variants.find(v=>v.id===variant).price_cents,1500);
        assert.equal(JSON.stringify(priced).includes('floor_cents'),false);
        await call('/api/cart/items/'+product,{cookie,method:'PUT',status:204,body:{quantity:1,variant_id:variant}});
        const pricedCart = (await call('/api/cart',{cookie})).result;
        assert.equal(pricedCart.items.find(l=>l.variant_id===variant).unit_cents,1500);
        console.log('Catalog pricing smoke passed for calculated prices, variant overrides, confidentiality and stale revisions.');
    }
    await additionalModelFormats(customer);
    await notificationSmoke(customer,stranger,staff,customOrder.id);
    await documentSmoke(customer,stranger,staff,customOrder.id);
    const { result: disposable } = await call('/api/studio/projects', { cookie, method: 'POST', body: { title: 'Disposable', method: 'text' } });
    await call('/api/studio/projects/' + disposable.id + '/state', { cookie, method: 'PATCH', status: 204, body: { state: 'deleted' } });
    await call('/api/studio/projects/' + disposable.id, { cookie, status: 404 });
    await call('/api/studio/notifications', { cookie });
    const reliefProject=await printablePersonalization(customer,stranger,staff);
    const curved=await curvedPersonalization(customer,stranger,staff);
    if (process.env.STUDIO_SMOKE_BROWSER) {
        const browserQuote=randomUUID();
        await call('/api/catalog/customization/'+product+'/requests/'+browserQuote,{cookie,method:'POST',status:204,
            body:{scale_percent:100,quantity:1}});
        await call('/api/admin/customization/requests/'+customer.id+'/'+browserQuote,{cookie:admin,method:'POST',status:204,
            body:{quoted_cents:10000,note:'Fixture saved offer',validity_days:14}});
        await chromium(customer, staff, created.id, partner, manufacturingOrder, portalRun?.operator, request.id, customOrder.id, stranger,
            [{customization:browserQuote},{manufacturing:shippingQuote.id}],stockItem,reliefProject,professional.id,designerFixture);
    }
    if(portalRun)await quotedReassignmentSmoke(customer,staff,portalRun,order.id,otherPartner);
    const beforeBranch=(await call(path,{cookie})).result;
    const branchUrl=path+'/versions/'+upload.version+'/branch';
    const branchBody={revision:beforeBranch.revision};
    await call(branchUrl,{cookie:stranger.cookie,method:'POST',status:404,body:branchBody});
    const sendBranch=()=>fetch(new URL(branchUrl,app),{method:'POST',
        headers:{Origin:app.origin,Cookie:cookie,'Content-Type':'application/json'},body:JSON.stringify(branchBody)});
    const attempts=await Promise.all([sendBranch(),sendBranch()]);
    assert.deepEqual(attempts.map(response=>response.status).sort(),[200,409]);
    const saved=(await attempts.find(response=>response.ok).json()).version;
    assert.ok(saved,'One concurrent branch should succeed');
    const branched=(await call(path,{cookie})).result;
    const baseline=beforeBranch.versions.find(version=>version.id===upload.version);
    const copy=branched.versions.find(version=>version.id===saved);
    assert.equal(branched.revision,beforeBranch.revision+1);
    assert.equal(branched.active_version,saved);
    assert.equal(branched.versions.length,beforeBranch.versions.length+1);
    assert.equal(copy.parent_id,baseline.id);
    assert.equal(copy.file_id,baseline.file_id);
    assert.equal(copy.review,null);
    assert.equal(copy.can_preview,true);
    assert.deepEqual(copy.geometry,baseline.geometry);
    assert.deepEqual(branched.specification,baseline.snapshot.specification??baseline.snapshot);
    await call(path+'/versions/'+baseline.id+'/restore',{cookie,method:'POST',status:204});
    await call(path+'/versions/'+saved,{cookie,method:'DELETE',status:204});
    await call(path+'/files/'+baseline.file_id,{cookie});
    console.log('Studio branching smoke passed for concurrent revisions, private access, shared geometry and independent review.');
    const beforeRotation=(await call(path,{cookie})).result;
    const orientUrl=path+'/versions/'+dimensioned.version+'/orient';
    const orientBody={revision:beforeRotation.revision,axis:'x',quarter_turns:1};
    await call(orientUrl,{cookie:stranger.cookie,method:'POST',status:404,body:orientBody});
    await call(orientUrl,{cookie,method:'POST',status:400,body:{...orientBody,quarter_turns:0}});
    const rotation=(await call(orientUrl,{cookie,method:'POST',body:orientBody})).result;
    await call(orientUrl,{cookie,method:'POST',status:409,body:orientBody});
    const afterRotation=(await call(path,{cookie})).result;
    const oriented=afterRotation.versions.find(version=>version.id===rotation.version);
    assert.equal(oriented.parent_id,dimensioned.version);
    assert.equal(oriented.review,null);
    assert.equal(oriented.can_preview,false);
    assert.deepEqual(oriented.geometry.dimensions,[100,80,100]);
    assert.equal(afterRotation.specification.height_mm,80);
    await call(path+'/files/'+oriented.file_id,{cookie,status:404});
    await call('/api/admin/studio/projects/'+created.id+'/versions/'+rotation.version+'/review',{
        cookie:admin,method:'POST',status:204,body:{decision:'approved',note:'Reviewed rotated fixture.'},
    });
    await call(path+'/files/'+oriented.file_id,{cookie});
    console.log('Studio rotation smoke passed for dimension changes, source lineage, stale revisions and review gating.');
    const assemblyService=(await call(path+'/services',{cookie,method:'POST',body:{kind:'manufacturing'}})).result;
    const assemblyPath='/api/admin/studio/services/'+assemblyService.id+'/quote';
    const assemblyInput={cents:4100,days:14,note:'Fixture assembly quotation',version:dimensioned.version,
        components:[{version:rotation.version,quantity:3}],assembly_unit_cents:90};
    await call(assemblyPath,{cookie:admin,method:'POST',body:{...assemblyInput,components:[
        {version:dimensioned.version,quantity:3}]},status:400});
    const assemblyQuote=(await call(assemblyPath,{cookie:admin,method:'POST',body:assemblyInput})).result;
    const assemblySnapshot=()=>JSON.parse(sql("SELECT snapshot->'manufacturing_estimate' FROM studio_quotes WHERE id='"+assemblyQuote.id+"'"));
    const frozenAssembly=assemblySnapshot();
    assert.equal(frozenAssembly.source,'component_assembly');
    assert.equal(frozenAssembly.components[0].quantity_per_assembly,3);
    assert.equal(frozenAssembly.components[0].estimate.quantity,3*frozenAssembly.quantity);
    assert.equal(frozenAssembly.assembly_cost_cents,90*frozenAssembly.quantity);
    assert.equal(frozenAssembly.production_cost_cents,
        frozenAssembly.components[0].estimate.production_cost_cents+frozenAssembly.assembly_cost_cents);
    await call('/api/admin/studio/projects/'+created.id+'/versions/'+rotation.version+'/review',{
        cookie:admin,method:'POST',status:204,body:{decision:'approved',note:'Component weight revision.',approved_weight_g:72},
    });
    assert.deepEqual(assemblySnapshot(),frozenAssembly);
    const customerAssembly=(await call(path,{cookie})).result.requests.find(item=>item.id===assemblyService.id).quote;
    assert.equal(customerAssembly.amount_cents,4100);
    assert.equal(customerAssembly.assembly_cost,null);
    console.log('Assembly costing smoke passed for reviewed components, exact batch costs, private evidence and frozen quotes.');

    if(['true','operational'].includes(process.env.STUDIO_SMOKE_SLICER_FIXTURE)){
        const operational=process.env.STUDIO_SMOKE_SLICER_FIXTURE==='operational';
        const slicer='/api/admin/studio/slicer';
        const body={id:randomUUID(),revision:0,name:'Approved fixture profile',enabled:true,parameters:{
            bed_width_mm:220,bed_depth_mm:220,bed_height_mm:250,nozzle_microns:400,layer_microns:200,
            filament_microns:1750,density_mg_per_cm3:1240,infill_percent:20,perimeters:2,
        }};
        const save=(data,status=204)=>call(slicer,{cookie:admin,method:'POST',body:data,status});
        await save({...body,parameters:{...body.parameters,post_process:'disallowed fixture'}},422);
        await save({...body,parameters:{...body.parameters,layer_microns:400}},400);
        await save(body);
        const {result: configuration}=await call(slicer,{cookie:admin});
        assert.equal(configuration.available,true);
        const fixtureProfile=configuration.profiles.find(item=>item.id===body.id);
        assert.equal(fixtureProfile.revision,1);
        await call(slicer,{cookie,status:401});
        const sliceProject=operational?reliefProject.project:created.id;
        const sliceVersion=operational?reliefProject.version:rotation.version;
        const queue='/api/admin/studio/projects/'+sliceProject+'/versions/'+sliceVersion+'/slices';
        const request={id:randomUUID(),profile:body.id,profile_revision:1};
        await call(queue,{cookie:admin,method:'POST',body:{...request,profile_revision:2},status:409});
        await call(queue,{cookie,method:'POST',body:request,status:401});
        await call(queue,{cookie:admin,method:'POST',body:request});
        assert.equal((await call(queue,{cookie:admin,method:'POST',body:request})).result.id,request.id);
        const history='/api/admin/studio/projects/'+sliceProject+'/slices';
        let record;
        for(let count=0;count<150;count++){
            record=(await call(history,{cookie:admin})).result.find(row=>row.id===request.id);
            if(record&&['complete','failed'].includes(record.status))break;
            await new Promise(resolve=>setTimeout(resolve,300));
        }
        assert.equal(record?.status,'complete',JSON.stringify(record));
        if(operational){
            assert.ok(record.seconds>0&&record.material_mg>0);
            console.log('PrusaSlicer operational estimate: '+record.seconds+' seconds, '+record.material_mg+' mg.');
            sql("UPDATE studio_materials SET support_percent=0 WHERE name='"+reliefProject.material+"'");
            const studioPath='/api/studio/projects/'+sliceProject;
            const studioProject=(await call(studioPath,{cookie})).result;
            await call(studioPath+'/manufacturing-options',{cookie,method:'POST',body:{
                revision:studioProject.revision,version:sliceVersion,profile:reliefProject.profile,
                colors:[reliefProject.swatches[0]],finish:'Matte'
            }});
            const estimateUrl=studioPath+'/versions/'+sliceVersion+'/estimate';
            const estimate=(await call(estimateUrl,{cookie})).result;
            assert.equal(estimate.basis,'operational_slicer');
            assert.equal(estimate.print_seconds,record.seconds);
            assert.equal(estimate.confidence,'sliced_model');
            sql("UPDATE studio_materials SET infill_percent=21 WHERE name='"+reliefProject.material+"'");
            assert.equal((await call(estimateUrl,{cookie})).result.basis,'formula');
            console.log('Shared estimator passed operational result selection and formula fallback.');
            for(const [label,projectId,versionId] of [
                ['cylinder',curved.project,curved.version],
                ['raised cylinder',curved.project,curved.lettering],
                ['drilled solid',reliefProject.project,reliefProject.cut],
                ['extracted component',reliefProject.project,reliefProject.manufacturingVersion],
                ['hollow shell',reliefProject.project,reliefProject.hollow],
            ]){
                const job={id:randomUUID(),profile:body.id,profile_revision:1};
                const base='/api/admin/studio/projects/'+projectId;
                await call(base+'/versions/'+versionId+'/slices',{cookie:admin,method:'POST',body:job});
                let sliced;
                for(let poll=0;poll<150;poll++){
                    sliced=(await call(base+'/slices',{cookie:admin})).result.find(row=>row.id===job.id);
                    if(sliced&&['complete','failed'].includes(sliced.status))break;
                    await new Promise(resolve=>setTimeout(resolve,300));
                }
                assert.equal(sliced?.status,'complete',label+' '+JSON.stringify(sliced));
                assert.equal(sliced.profile_revision,1);
                assert.ok(sliced.seconds>0&&sliced.material_mg>0);
                console.log('PrusaSlicer '+label+': '+sliced.seconds+' seconds, '+sliced.material_mg+' mg.');
            }
        }else{
            assert.equal(record.seconds,4812);
            assert.equal(record.material_mg,12346);
        }
        assert.equal(record.version_id,sliceVersion);
        assert.equal(record.profile_revision,1);
        console.log('Studio slicer process fixture passed for private inputs, fixed flags, bounded profile fields and saved estimates.');
    }
    {
        const ageAccount=await account();
        const studioConfig='/api/admin/studio/configuration';
        const policy=(await call(studioConfig,{cookie:admin})).result.settings;
        const updatePolicy=body=>call(studioConfig,{cookie:admin,method:'POST',status:204,body});
        const state=async ()=>(await call('/api/studio',{cookie:ageAccount.cookie})).result;
        const override=(body,status=204)=>call('/api/admin/studio/customers/'+ageAccount.id,{cookie:admin,method:'POST',status,body});
        const baseOverride={free_allowance:4,daily_micros:null,suspended:false,reason:'Fixture allowance age'};
        sql("UPDATE users SET email_verified_at=now()-interval '31 days' WHERE id='"+ageAccount.id+"'");
        await call('/api/admin/studio/customers/'+ageAccount.id+'/grants',{
            cookie:admin,method:'POST',status:204,body:{amount:3,expires_days:10,reason:'Fixture paid balance'},
        });
        try{
            await updatePolicy({...policy,free_allowance:4,free_lifetime_days:30,recurrence:'month'});
            const expired=await state();
            assert.equal(expired.free,0);
            assert.equal(expired.granted,3);
            assert.ok(Date.parse(expired.free_expires_at)<Date.now());
            await override({...baseOverride,free_lifetime_days:0},400);
            await override({...baseOverride,free_lifetime_days:45});
            const extended=await state();
            assert.equal(extended.free,4);
            assert.equal(extended.granted,3);
            assert.ok(Date.parse(extended.free_expires_at)>Date.now());
            await override({...baseOverride,free_allowance:6});
            const legacy=await state();
            assert.equal(legacy.free,6);
            assert.equal(legacy.free_expires_at,extended.free_expires_at);
            await override({...baseOverride,free_lifetime_days:null});
            const inherited=await state();
            assert.equal(inherited.free,0);
            assert.equal(inherited.granted,3);
            assert.equal(inherited.free_expires_at,expired.free_expires_at);
        }finally{
            const current=(await call(studioConfig,{cookie:admin})).result.settings;
            await updatePolicy({...policy,revision:current.revision});
        }
        console.log('Studio allowance expiry smoke passed for the verified-account window, overrides and independent grants.');
        const {result: limitedProject}=await call('/api/studio/projects',{
            cookie:ageAccount.cookie,method:'POST',body:{title:'Customer-limit fixture',method:'text'},
        });
        const projectUrl='/api/studio/projects/'+limitedProject.id;
        const {result: projectPolicy}=await call(projectUrl,{cookie:ageAccount.cookie});
        const updateLimits=body=>override({...baseOverride,...body});
        const customerLimits='/api/admin/studio/customers/'+ageAccount.id;
        const generate=()=>call(projectUrl+'/generate',{cookie:ageAccount.cookie,method:'POST',status:429,body:{
            id:randomUUID(),revision:projectPolicy.revision,operation:'text',prompt:'A pen tray',confirmed:true,
        }});
        await override({...baseOverride,model_jobs_per_day:101},400);
        await updateLimits({generations_per_project:0,model_jobs_per_day:null,conversations_per_day:0});
        await generate();
        await call(projectUrl+'/conversation',{cookie:ageAccount.cookie,method:'POST',status:429,body:{
            id:randomUUID(),revision:projectPolicy.revision,text:'A tray for pens',
        }});
        await updateLimits({generations_per_project:null,model_jobs_per_day:0});
        await generate();
        await call(customerLimits,{cookie:ageAccount.cookie,status:401});
        const {result: savedLimits}=await call(customerLimits,{cookie:admin});
        assert.equal(savedLimits.generations_per_project,null);
        assert.equal(savedLimits.model_jobs_per_day,0);
        assert.equal(savedLimits.conversations_per_day,0);
        assert.equal(savedLimits.reason,undefined);
        console.log('Studio customer service limits smoke passed for distinct zero quotas and staff-only configuration.');
    }
    const adjustmentProduct=randomUUID();
    sql("INSERT INTO catalog_products(id,category_id,name,slug,description,sku,price_cents,stock,made_to_order,published,material,color,height_mm,width_mm,depth_mm,weight_g) VALUES('"
        +adjustmentProduct+"','"+category+"','Finished stock audit','"+adjustmentProduct+"','','"+adjustmentProduct+"',1200,1,false,true,'PLA','Blue',120,50,80,100)");
    const exceptions='/api/admin/catalog/products/'+adjustmentProduct+'/stock-exceptions';
    const movement=(entry,who=admin,status=204)=>call(exceptions,{cookie:who,method:'POST',body:entry,status});
    const damage={id:randomUUID(),kind:'damage',quantity:-1,reason:'Fixture damaged available unit'};
    await movement(damage,cookie,401);
    await movement(damage);
    await movement(damage);
    await movement({...damage,id:randomUUID()},admin,409);
    await movement({id:randomUUID(),kind:'adjustment',quantity:2,reason:'Fixture counted stock'});
    await call('/api/cart/items/'+adjustmentProduct,{cookie,method:'PUT',body:{quantity:1},status:204});
    const stockCheckout='/api/checkout/collection';
    const stockQuote=(await call(stockCheckout,{cookie})).result;
    const stockOrder=(await call(stockCheckout,{cookie,method:'POST',body:{key:randomUUID(),offer_version:stockQuote.offer_version,
        total_cents:stockQuote.total_cents,revision:stockQuote.revision}})).result.id;
    const stockOrderPath='/api/admin/orders/'+stockOrder;
    const sold=(await call('/api/orders/'+stockOrder,{cookie})).result.items.find(item=>item.product_id===adjustmentProduct);
    const restock={id:randomUUID(),kind:'return_restock',quantity:1,order_line_id:sold.id,reason:'Fixture inspected return'};
    await movement(restock,admin,404);
    await call(stockOrderPath,{cookie:admin,method:'POST',body:'confirm_payment',status:204});
    await call(stockOrderPath,{cookie:admin,method:'POST',body:'fulfill',status:204});
    await movement(restock);
    await movement({...restock,id:randomUUID(),kind:'return_damaged'},admin,409);
    const stockLedger=(await call(exceptions,{cookie:admin})).result;
    assert.equal(stockLedger.length,3);
    assert.equal(stockLedger[0].after_stock-stockLedger[0].before_stock,1);
    assert.equal(sql("SELECT stock FROM catalog_products WHERE id='"+adjustmentProduct+"'"),'2');
    const stockReport='/api/admin/catalog/products/'+adjustmentProduct+'/stock-report';
    await call(stockReport,{cookie,status:401});
    await call(stockReport,{cookie:admin,method:'POST',body:{threshold:2},status:204});
    const stockRow=(await call(stockReport,{cookie:admin})).result[0];
    assert.deepEqual([stockRow.available,stockRow.reserved,stockRow.sold,stockRow.returned,stockRow.damaged,stockRow.low_stock],
        [2,0,1,1,1,true]);
    await call(stockReport,{cookie:admin,method:'POST',body:{threshold:null},status:204});
    assert.equal((await call(stockReport,{cookie:admin})).result[0].low_stock,false);
    console.log('Finished stock exceptions passed for authorization, replay, damage, fulfilled returns and unit caps.');
    console.log('Studio HTTP smoke passed with local fixtures. Project ' + created.id);
}
const focusListing = process.env.STUDIO_SMOKE_MIXED_COLLECTION_LISTING;
(focusListing ? runMixedCollectionFixture(focusListing) : main())
    .catch(error => { console.error(error.stack); process.exitCode = 1; });
