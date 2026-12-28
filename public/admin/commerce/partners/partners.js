import { $, api, formAction, input, node, show } from '/studio/ui.js';
import { financeHistory } from '/manufacturing/finance.js';

const root='/api/admin/manufacturing/partners';
const chooser=$('partner');
const locationChooser=$('location');
const offerChooser=$('offer');
const company=$('company'),locationForm=$('location-form'),offerForm=$('offer-form'),performance=$('performance');
const companyFields=[
    ['Company name','company','text',true],['Primary contact','contact','text',true],['Email','email','email',true],['Phone','phone','tel'],
    ['Available for new work','enabled','checkbox'],['Selection priority','priority','number',true],
    ['Payment terms (days)','payment_terms_days','number',true],['Quality standards','quality_standard','textarea'],
    ['Availability notes','availability_note','textarea'],
];
const locationFields=[
    ['Location name','label','text',true],['Business address','address','text',true],
    ['Canadian regions served (province codes separated by commas)','regions','text'],
    ['Location available','enabled','checkbox'],['Ships to Ravan3D','ships_to_ravan','checkbox'],
    ['Ships directly to customers','ships_direct','checkbox'],['Allows collection','allows_collection','checkbox'],
    ['Shipping notes','shipping_note','textarea'],
];
const offerFields=[
    ['Location','location_id','select',true],['Capability available','enabled','checkbox'],
    ['Printing technology','technology','text',true],['Material','material','text',true],['Color','color','text'],['Surface finish','finish','text'],
    ['Additional available colors (comma-separated)','additional_colors','text'],
    ['Maximum colors per item','max_colors','number',true],
    ['Achievable tolerance (?m)','tolerance_microns','number'],
    ['Minimum printable feature (?m)','minimum_feature_microns','number'],
    ['Maximum width (mm)','width_mm','number',true],['Maximum depth (mm)','depth_mm','number',true],
    ['Maximum height (mm)','height_mm','number',true],['Unit cost (CAD cents)','unit_cents','number',true],
    ['Setup fee (CAD cents)','setup_cents','number',true],['Estimated shipping (CAD cents)','shipping_cents','number',true],
    ['Minimum quantity','min_quantity','number',true],['Turnaround (days)','turnaround_days','number',true],
    ['Manufacturing restrictions','restrictions','textarea'],
];
const notes=[['Category','category','select',true],['Observation','note','textarea',true]];
const categories=[['Quality','quality'],['On time','on_time'],['Late','late'],['Rework','rework'],['Reliability','reliability']];
let state;
let companyDraft,locationDraft,offerDraft;

function options(field,items,placeholder,chosen=''){
    field.replaceChildren(new Option(placeholder,''),...items.map(([label,value])=>new Option(label,value)));
    field.value=chosen;
}

function fields(form,descriptor,record,label,choices={}){
    form.replaceChildren();
    for(const [title,key,type,required] of descriptor){
        const [wrapper,control]=input(title,type,{name:key,required:Boolean(required)});
        if(type==='select')control.replaceChildren(...choices[key].map(([name,value])=>new Option(name,value)));
        if(type==='checkbox')control.checked=Boolean(record[key]);
        else control.value=type==='select'?(record[key]??choices[key][0]?.[1]??''):(record[key]??'');
        if(type==='number'){control.min='0';control.step='1';}
        form.append(wrapper);
    }
    form.append(node('button',label));
}

function payload(form,descriptor){
    return Object.fromEntries(descriptor.map(([,key,type])=>{
        const element=form.elements[key];
        const value=type==='checkbox'?element.checked:type==='number'?Number(element.value):element.value.trim();
        return [key,value];
    }));
}

function drawLocation(){
    const existing=state.locations.find(row=>row.id===locationChooser.value);
    locationDraft=existing??{id:crypto.randomUUID(),enabled:true,regions:[]};
    fields(locationForm,locationFields,{...locationDraft,regions:locationDraft.regions.join(', ')},'Save location');
}

function drawOffer(){
    offerDraft=state.offers.find(row=>row.id===offerChooser.value)??{
        id:crypto.randomUUID(),enabled:true,setup_cents:0,shipping_cents:0,unit_cents:0,min_quantity:1,turnaround_days:5,
    };
    fields(offerForm,offerFields,{...offerDraft,max_colors:offerDraft.max_colors??1,additional_colors:(offerDraft.additional_colors??[]).join(', ')},'Save capability',{location_id:state.locations.map(row=>[row.label,row.id])});
}

async function load(selected=chooser.value){
    const rows=await api(root);
    options(chooser,rows.map(row=>[row.company+(row.enabled?'':' (unavailable)'),row.id]),'New partner',selected);
    state=chooser.value?await api(root+'/'+chooser.value):null;
    companyDraft=state?.partner??{id:crypto.randomUUID(),enabled:false,priority:0,payment_terms_days:30};
    fields(company,companyFields,companyDraft,'Save company');
    $('directory').hidden=false;
    $('details').hidden=!state;
    if(!state)return;
    $('partner-financial-history').replaceChildren(financeHistory(root+'/'+chooser.value+'/finance'));
    options(locationChooser,state.locations.map(row=>[row.label,row.id]),'New location');
    options(offerChooser,state.offers.map(row=>[[row.technology,row.material,row.color,row.finish].filter(Boolean).join(' · '),row.id]),'New capability');
    $('capabilities').hidden=state.locations.length===0;
    drawLocation();drawOffer();
    fields(performance,notes,{},'Record observation',{category:categories});
    const response=await fetch(root+'/'+chooser.value+'/accounts',{cache:'no-store'});
    $('portal-access').hidden=!response.ok;
    if(response.ok){
        const accounts=await response.json();
        $('portal-accounts').replaceChildren(...accounts.map(account=>
            node('li',account.email+' · '+(account.enabled?'Enabled':'Disabled'))));
    }
    $('history').replaceChildren(...state.performance.map(row=>{
        const title=categories.find(([,key])=>key===row.category)?.[0]??row.category;
        return node('li',new Date(row.created_at).toLocaleDateString('en-CA')+' · '+title+' · '+row.note);
    }));
}

chooser.addEventListener('change',()=>load().catch(error=>show(error.message,true)));
locationChooser.addEventListener('change',drawLocation);
offerChooser.addEventListener('change',drawOffer);
formAction(company,async()=>{
    const id=companyDraft.id;
    await api(root,{method:'POST',body:{id,...payload(company,companyFields)}});
    await load(id);show('Company saved.');
});
formAction(locationForm,async()=>{
    const body={id:locationDraft.id,...payload(locationForm,locationFields)};
    body.regions=body.regions.split(',').map(region=>region.trim().toUpperCase()).filter(Boolean);
    await api(root+'/'+chooser.value+'/locations',{method:'POST',body});
    await load();locationChooser.value=body.id;drawLocation();show('Location saved.');
});
formAction(offerForm,async()=>{
    const body={id:offerDraft.id,...payload(offerForm,offerFields)};
    body.additional_colors=body.additional_colors.split(',').map(color=>color.trim()).filter(Boolean);
    body.tolerance_microns=body.tolerance_microns||null;
    body.minimum_feature_microns=body.minimum_feature_microns||null;
    await api(root+'/'+chooser.value+'/offers',{method:'POST',body});
    await load();offerChooser.value=body.id;drawOffer();show('Capability saved.');
});
formAction(performance,async()=>{
    await api(root+'/'+chooser.value+'/performance',{method:'POST',body:payload(performance,notes)});
    await load();show('Observation recorded.');
});
formAction($('portal-account'),async form=>{
    await api(root+'/'+chooser.value+'/accounts',{method:'POST',body:{
        email:form.elements.email.value.trim(),enabled:form.elements.enabled.checked,
    }});
    form.reset();
    await load();show('Portal access saved.');
});
load().catch(error=>show(error.message,true));
