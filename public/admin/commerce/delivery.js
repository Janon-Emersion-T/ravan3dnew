'use strict';

const deliverySection=document.getElementById('delivery-configuration');
const deliveryFeedback=document.getElementById('delivery-configuration-status');
const provinces=['AB','BC','MB','NB','NL','NS','NT','NU','ON','PE','QC','SK','YT'];
const zoneFields=[
    ['province','Province or territory','province'],['postal_prefix','Postal prefix (blank for province-wide)','text'],
    ['enabled','Serve this zone','checkbox'],['name','Delivery service name','text'],['carrier','Carrier','text'],
    ['base_cents','Base charge per parcel (CAD cents)','number'],['per_kg_cents','Charge per billable kg (CAD cents)','number'],
    ['free_from_cents','Free delivery from (CAD cents, optional)','optional'],
    ['tare_g','Empty package weight (g)','number'],['max_gross_g','Maximum loaded weight (g)','number'],
    ['length_mm','Outer length (mm)','number'],['width_mm','Outer width (mm)','number'],['height_mm','Outer height (mm)','number'],
    ['padding_mm','Wall and padding on each side (mm)','number'],['dim_divisor','Dimensional divisor (cm³/kg, zero disables)','number'],
];
const taxFields=[['province','Province or territory','province']];
for(const code of ['gst','hst','pst','qst']){
    taxFields.push([code+'_bps',code.toUpperCase()+' basis points','number'],
        [code+'_shipping','Apply '+code.toUpperCase()+' to shipping','checkbox']);
}

const taxControlFields=[
    ['province','Province or territory','province'],
    ['component','Tax component','tax_component'],
    ['starts_on','Effective date (UTC)','date'],
    ['expires_on','Expiry date (UTC)','optional_date'],
    ['enabled','Active','checkbox'],
];
const taxExemptionFields=[
    ['user_id','Customer ID','text'],
    ...taxControlFields.map(field=>field[0]==='expires_on'?['expires_on','Expiry date (UTC)','date']:field),
    ['evidence_reference','Evidence reference','text'],
];

function configForm(holder,fields,data,endpoint,refresh){
    const form=element('form');
    for(const [key,name,type] of fields){
        const label=element('label',name);
        const field=element(['province','tax_component'].includes(type)?'select':'input');
        field.name=key;
        if(type==='province'){
            for(const province of provinces)field.add(new Option(province,province));
        }else if(type==='tax_component'){
            for(const code of ['GST','HST','PST','QST'])field.add(new Option(code,code));
        }else{
            field.type=type==='number'||type==='optional'?'number':type==='optional_text'?'text':type==='optional_date'?'date':type;
            if(field.type==='number'){field.min='0';field.step='1';}
        }
        if(type==='checkbox')field.checked=Boolean(data[key]);
        else{
            field.value=data[key] ?? '';
            field.required=!type.startsWith('optional')&&key!=='postal_prefix';
        }
        label.append(field);form.append(label);
    }
    const submit=element('button','Save');
    form.append(submit);
    holder.replaceChildren(form);
    form.addEventListener('submit',async event=>{
        event.preventDefault();
        submit.disabled=true;
        const values={};
        for(const [key,,type] of fields){
            const field=form.elements[key];
            values[key]=type==='checkbox'?field.checked:
                (type==='number'||type==='optional')?(field.value===''?null:Number(field.value)):type==='optional_date'&&!field.value?null:field.value;
        }
        if(endpoint==='/commerce/delivery')values.revision=data.revision;
        try{
            await api(endpoint,values);
            await refresh();
            deliveryFeedback.textContent='Delivery settings saved.';
        }catch(error){deliveryFeedback.textContent=error.message;}
        finally{submit.disabled=false;}
    });
}

function configurationEditor(id,rows,defaults,fields,endpoint,describe,refresh){
    const container=document.getElementById(id);
    const selector=element('select');
    const labels={
        'delivery-zones':['Delivery zone','Add a zone'],
        'delivery-taxes':['Destination tax rule','Add a province tax rule'],
        'delivery-tax-registrations':['Registration','Add a registration'],
        'delivery-tax-exemptions':['Customer exemption','Add an exemption'],
    };
    selector.setAttribute('aria-label',labels[id][0]);
    selector.add(new Option(labels[id][1],''));
    rows.forEach((record,index)=>selector.add(new Option(describe(record),String(index))));
    const body=element('div');
    const show=()=>configForm(body,fields,selector.value===''?defaults:rows[Number(selector.value)],endpoint,refresh);
    selector.addEventListener('change',show);
    container.replaceChildren(selector,body);show();
}

async function loadDeliveryConfiguration(){
    try{
        const {policy,zones,tax_rules,tax_registrations}=await api('/commerce/delivery');
        configForm(document.getElementById('delivery-policy'),[
            ['enabled','Enable Canadian delivery','checkbox'],['transfer_instructions','Bank transfer instructions','text'],
            ['hold_hours','Unpaid hold (hours)','number'],
            ['stripe_tax_check','Require matching Stripe tax calculation','checkbox'],
            ['stripe_product_tax_code','Stripe product tax code','optional_text'],
            ['stripe_shipping_tax_code','Stripe shipping tax code','optional_text'],
        ],policy,'/commerce/delivery',loadDeliveryConfiguration);
        configurationEditor('delivery-zones',zones,{
            province:'ON',postal_prefix:'',enabled:false,base_cents:0,per_kg_cents:0,
            tare_g:0,max_gross_g:1000,length_mm:200,width_mm:150,height_mm:150,padding_mm:10,dim_divisor:0,
        },zoneFields,'/commerce/delivery/zones',z=>z.name+' · '+z.province+' '+z.postal_prefix,loadDeliveryConfiguration);
        configurationEditor('delivery-taxes',tax_rules,{province:'ON',gst_bps:0,hst_bps:0,pst_bps:0,qst_bps:0},
            taxFields,'/commerce/delivery/taxes',t=>t.province,loadDeliveryConfiguration);
        configurationEditor('delivery-tax-registrations',tax_registrations,{province:'ON',component:'HST',enabled:true},
            [...taxControlFields,['registration_reference','Registration reference','text']],
            '/commerce/delivery/tax-registrations',record=>record.province+' '+record.component,
            loadDeliveryConfiguration);
    }catch(error){deliveryFeedback.textContent=error.message;}
}
deliverySection.addEventListener('toggle',()=>{
    if(deliverySection.open)loadDeliveryConfiguration();
});

const exemptionSearch=document.getElementById('delivery-tax-exemption-search');
exemptionSearch.addEventListener('submit',async event=>{
    event.preventDefault();
    const customer=exemptionSearch.elements.user_id.value.trim();
    const endpoint='/commerce/delivery/tax-exemptions';
    const refresh=async()=>{
        const records=await api(endpoint+'?user_id='+encodeURIComponent(customer));
        configurationEditor('delivery-tax-exemptions',records,
            {user_id:customer,province:'ON',component:'HST',enabled:true},taxExemptionFields,endpoint,
            record=>record.province+' '+record.component,refresh);
    };
    try{
        await refresh();
        deliveryFeedback.textContent='';
    }catch(error){
        document.getElementById('delivery-tax-exemptions').replaceChildren();
        deliveryFeedback.textContent=error.message;
    }
});
