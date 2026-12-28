export const $ = id => document.getElementById(id);
export const CAD = new Intl.NumberFormat('en-CA', { style:'currency', currency:'CAD' });
export const money = cents => CAD.format(cents / 100);

export const methods = {
    text:'Text-to-3D', image:'Single image-to-3D', multiview:'Multiple views-to-3D',
    upload:'Modify an uploaded model', catalog:'Modify a Shop product', professional:'Professional design',
};
export const jobStates = {
    queued:'Queued', submitting:'Checking safety and submitting', submitted:'Accepted by Tripo',
    generating:'Generating', processing:'Processing', review:'Awaiting staff review', approved:'Approved',
    completed:'Completed', rejected:'Rejected', failed:'Failed', cancelled:'Cancelled', reconcile:'Staff reconciliation required',
};
export const activeJobs = new Set(['queued','submitting','submitted','generating','processing']);

export function node(tag, text, cls) {
    const item = document.createElement(tag);
    if (text !== undefined) item.textContent = text;
    if (cls) item.className = cls;
    return item;
}
export function geometryDetails(geometry) {
    const units=geometry.coordinate_units;
    const precision=value=>value.toLocaleString(undefined,{maximumSignificantDigits:5});
    const dimensions=geometry.dimensions.map(precision).join(' ? ');
    const metrics=[geometry.triangles.toLocaleString()+' triangles',dimensions+' '+units];
    if(geometry.surface_area>0)metrics.push('Area '+precision(geometry.surface_area)+' '+units+'?');
    if(geometry.solid_volume>0)metrics.push('Estimated volume '+precision(geometry.solid_volume)+' '+units+'?');
    const rows=[node('p',metrics.join(' ? '))];
    const checks=geometry.integrity;
    if(checks){
        const issues=[];
        if(checks.boundary_edges)issues.push(checks.boundary_edges+' boundary edges');
        if(checks.non_manifold_edges)issues.push(checks.non_manifold_edges+' non-manifold edges');
        if(checks.inconsistent_edges)issues.push(checks.inconsistent_edges+' edges with inconsistent winding');
        if(checks.degenerate_triangles)issues.push(checks.degenerate_triangles+' degenerate triangles');
        if(checks.face_crossing===true)issues.push('Non-coplanar face crossing detected');
        rows.push(node('p',issues.length?issues.join(' ? '):'Edge and degeneracy checks passed'));
        if(checks.face_crossing===false)rows.push(node('p','No non-coplanar face crossings detected.'));
    }
    return rows;
}

export function wallThicknessPanel(endpoint,showLocations=false) {
    const panel=node('details');
    const form=node('form');
    const [label,threshold]=input('Minimum feature to check (mm)','number',{
        min:0.05,max:100,step:0.01,value:1.2,required:true
    });
    const output=node('section');
    output.setAttribute('aria-live','polite');
    const submit=node('button','Sample wall thickness');
    submit.type='submit';
    form.append(label,submit);
    formAction(form,async()=>{
        output.replaceChildren(node('p','Sampling wall thickness...'));
        try{
            const {report}=await api(endpoint+'?'+new URLSearchParams({threshold_mm:threshold.value}));
            const min=report.sampled_min_mm;
            output.replaceChildren(
                node('p',min===null?'No reliable thickness samples.':'Smallest sampled thickness '+min.toFixed(3)+' mm'),
                node('p',report.measured+' usable samples of '+report.attempted
                    +' ? '+report.thinner_than_threshold+' below '+report.threshold_mm+' mm'),
                node('p','Sampling can miss thin areas.'),
            );
            if(report.boundary_shells!==1)output.append(node('p','Multiple boundary shells detected. A review can distinguish cavities from separate parts.'));
            if(report.review_required)output.append(node('p','Manufacturing review required.'));
            if(showLocations&&report.thin_locations_mm.length){
                const list=node('ul');
                for(const point of report.thin_locations_mm){
                    list.append(node('li',point.map(value=>value.toFixed(3)).join(', ')+' mm'));
                }
                output.append(node('p','Sample positions below the selected threshold'),list);
            }
        }catch(error){
            output.replaceChildren(node('p',error.message));
        }
    });
    panel.append(node('summary','Wall thickness'),form,output);
    return panel;
}

export function button(label, action) {
    const item = node('button', label);
    item.type = 'button';
    item.addEventListener('click', async () => {
        item.disabled = true;
        try { await action(); } catch (error) { show(error.message, true); }
        finally { item.disabled = false; }
    });
    return item;
}
export function link(label, href) {
    const item = node('a', label); item.href = href; return item;
}
export function show(message, focus = false) {
    const status = $('studio-status');
    status.textContent = message;
    if (focus) status.focus();
}
export async function api(path, {method='GET', body, file, signal} = {}) {
    const headers = {};
    if (file) {
        headers['x-file-name'] = file.name;
        headers['content-type'] = 'application/octet-stream';
    } else if (body !== undefined) headers['content-type'] = 'application/json';
    const response = await fetch(path, {method, headers, cache:'no-store', signal,
        body:file ?? (body === undefined ? undefined : JSON.stringify(body))});
    if (response.status === 401 && !location.pathname.startsWith('/admin/')) {
        location.assign('/login/?next=' + encodeURIComponent(location.pathname + location.search));
        throw new Error('Sign in to access the Studio.');
    }
    if (!response.ok) {
        const result = await response.json().catch(() => ({}));
        const error=new Error(result.error ?? ('Studio request failed (' + response.status + ').'));
        error.status=response.status;
        throw error;
    }
    return response.status === 204 ? null : response.json();
}
export function formAction(form, handler) {
    form.addEventListener('submit', async event => {
        event.preventDefault();
        const submit = event.submitter;
        if (submit) submit.disabled = true;
        show('');
        try { await handler(form, event); }
        catch (error) { show(error.message, true); }
        finally { if (submit) submit.disabled = false; }
    });
}
export function input(label, type, options={}) {
    const box = node('label', label);
    const field = node(type === 'textarea' ? 'textarea' : type === 'select' ? 'select' : 'input');
    if (type !== 'textarea' && type !== 'select') field.type = type;
    for (const [key,value] of Object.entries(options)) field[key] = value;
    box.append(field);
    return [box,field];
}
export async function modelViewer(container, url, controls, signal) {
    const { mount } = await import('/shop/model-viewer.js');
    const viewer = await mount(container, url, signal);
    const tools = [button('Reset view', () => viewer.reset()),
        button('Fullscreen', () => document.fullscreenElement ? document.exitFullscreen() : container.requestFullscreen())];
    if (viewer.direction) {
        for (const view of ['Front','Back','Left','Right','Top','Bottom']) {
            tools.push(button(view, () => viewer.direction(view.toLowerCase())));
        }
        const wire=button('Wireframe',()=>{
            wire.setAttribute('aria-pressed',String(viewer.wireframe()));
        });
        wire.setAttribute('aria-pressed','false');
        tools.push(button('Grid', () => viewer.grid()),button('Projection', () => viewer.projection()),
            button('Model bounds', () => viewer.measurements()),wire);
        const [colorLabel, color] = input('Preview colour','color',{value:'#e2e8f0'});
        const [finishLabel, finish] = input('Visual finish','select');
        for(const [label,value] of [['Model finish',''],['Matte','matte'],['Gloss','gloss'],['Metallic','metal']]){
            finish.add(new Option(label,value));
        }
        color.oninput = finish.onchange = () => viewer.appearance(color.value,finish.value);
        tools.push(colorLabel,finishLabel);
    }
    controls.replaceChildren(...tools);
    return viewer;
}
