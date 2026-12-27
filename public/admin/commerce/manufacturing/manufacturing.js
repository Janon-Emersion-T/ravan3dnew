import { $, api, formAction, input, money, node, show } from '/studio/ui.js';

const endpoint='/api/admin/manufacturing';
const query=new URLSearchParams(location.search);
const search=$('search');
const work=$('work');
let order=query.get('order')??'';
search.elements.order.value=order;
const allowed={issued:['accepted','rejected','cancelled'],accepted:['printing','cancelled'],
    printing:['quality_check','cancelled'],quality_check:['ready','printing','cancelled'],ready:['completed','cancelled']};
const labels={issued:'Issued',accepted:'Accepted',printing:'Printing',quality_check:'Quality check',
    ready:'Ready',completed:'Completed',cancelled:'Cancelled',rejected:'Rejected'};
const terminalFailure=new Set(['cancelled','rejected']);

function assignmentForm(line,offers){
    const form=node('form');
    const [capability,select]=input('Partner capability','select',{required:true,name:'offer'});
    select.replaceChildren(new Option('Select a capability',''),...offers.map(offer=>new Option(offer.name,offer.id)));
    const [destination,direction]=input('Destination','select',{name:'destination'});
    direction.replaceChildren(new Option('Deliver to Ravan3D','ravan'),new Option('Deliver directly to customer','direct'),
        new Option('Collection at partner location','collection'));
    const [guidance,instruction]=input('Manufacturing instructions','textarea',{name:'instruction',maxLength:1000});
    const key=crypto.randomUUID();
    const [channel,method]=input('Assignment channel','select',{name:'channel'});
    method.replaceChildren(new Option('Manual record','manual'),new Option('Send to partner portal','portal'));
    const [file,share]=input('Share approved Studio model after acceptance','checkbox',{name:'file'});
    file.hidden=true;
    method.addEventListener('change',()=>{file.hidden=method.value!=='portal';if(file.hidden)share.checked=false;});
    form.append(capability,destination,channel,file,guidance,node('button','Record assignment'));
    formAction(form,async()=>{
        await api(endpoint+'/orders/'+order+'/lines/'+line.id,{method:'POST',
            body:{key,offer_id:select.value,destination:direction.value,instruction:instruction.value,
                channel:method.value,share_approved_file:share.checked}});
        await load();
        show('Manual assignment recorded.');
    });
    return form;
}

function assignmentDetail(row){
    const section=node('section');
    section.append(node('h3',row.cost.partner+' · '+labels[row.state]),node('p','Estimated partner charge '+money(row.cost.total_cents)));
    const history=node('ul');
    for(const event of row.events){
        history.append(node('li',labels[event.state]+(event.note?' · '+event.note:'')));
    }
    section.append(history);
    if(!allowed[row.state])return section;
    const form=node('form');
    const [stage,select]=input('Manufacturing status','select',{name:'state'});
    select.replaceChildren(...allowed[row.state].map(state=>new Option(labels[state],state)));
    const [comment,note]=input('Notes (required for rejection or cancellation)','textarea',{name:'note',maxLength:1000});
    form.append(stage,comment,node('button','Update status'));
    formAction(form,async()=>{
        await api(endpoint+'/assignments/'+row.id,{method:'POST',body:{state:select.value,note:note.value}});
        await load();
        show('Manufacturing status recorded.');
    });
    section.append(form);
    return section;
}

async function load(){
    work.replaceChildren();
    if(!order)return;
    const [record,offers]=await Promise.all([api(endpoint+'/orders/'+order),api(endpoint+'/offers')]);
    if(record.items.length===0){work.append(node('p','This order has no items requiring partner production.'));return;}
    for(const line of record.items){
        const section=node('section');
        section.append(node('h2',line.quantity+' × '+line.name));
        section.append(...line.assignments.map(assignmentDetail));
        const active=line.assignments.some(row=>!terminalFailure.has(row.state));
        if(!active&&record.status==='paid')section.append(assignmentForm(line,offers));
        work.append(section);
    }
}

formAction(search,async()=>{
    const value=search.elements.order.value.trim();
    if(!/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(value))throw new Error('Enter a valid order UUID.');
    order=value;
    history.replaceState(null,'','?order='+encodeURIComponent(order));
    await load();
});
load().catch(error=>show(error.message,true));
