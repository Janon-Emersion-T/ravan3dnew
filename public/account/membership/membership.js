import { $, api, link, node, show } from '/studio/ui.js';

async function load(){
    const membership=await api('/api/account/membership');
    if(!membership){show('Your account has no active membership tier.');return;}
    $('benefits').append(node('h2',membership.name),
        node('p',membership.source==='manual'?'Assigned by Ravan3D':'Qualified by paid orders'),
        node('p',(membership.discount_basis_points/100).toLocaleString()+'% off eligible catalog items'),
        node('p',membership.monthly_credits+' Studio credits per calendar month'),
        link('View Studio credit balance','/studio/'));
}
load().catch(error=>show(error.message,true));
