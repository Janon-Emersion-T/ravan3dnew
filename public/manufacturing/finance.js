import { api, button, formAction, input, money, node, show } from '/studio/ui.js';

const chargeLabels={
    manufacturing_cents:'Manufacturing',setup_cents:'Setup',shipping_cents:'Shipping',
    rework_cents:'Rework',cancellation_cents:'Cancellation',
};
const states={submitted:'Awaiting approval',approved:'Approved',disputed:'Disputed',rejected:'Rejected'};

async function downloadPdf(path, body) {
    const response = await fetch(path, { method: 'POST', cache: 'no-store',
        headers: body && { 'Content-Type': 'application/json' }, body: body && JSON.stringify(body) });
    if (!response.ok) {
        const error = await response.json().catch(() => ({}));
        throw new Error(error.error ?? 'Unable to download this document.');
    }
    const blobUrl = URL.createObjectURL(await response.blob());
    const link = document.createElement('a');
    link.href = blobUrl;
    link.download = response.headers.get('content-disposition')?.match(/filename=([A-Z0-9-]+\.pdf)/)?.[1] ?? 'document.pdf';
    link.click();
    setTimeout(() => URL.revokeObjectURL(blobUrl), 1000);
}

export function invoiceLedger(base, staff) {
    const details=node('details');
    const body=node('div');
    details.append(node('summary','Partner invoices'),
        button('Download purchase order PDF', () => downloadPdf(base.replace(/\/invoices$/, '/purchase-order'))), body);

    function submitForm(){
        const form=node('form');
        const [label,reference]=input('Invoice reference','text',{required:true,maxLength:100});
        form.append(label);
        const components={};
        for(const [key,name] of Object.entries(chargeLabels)){
            const [field,control]=input(name+' (CAD cents)','number',{min:0,max:100000000,step:1,value:0,required:true});
            components[key]=control;
            form.append(field);
        }
        const [remarks,note]=input('Invoice note','textarea',{maxLength:1000});
        form.append(remarks,node('button','Submit invoice'));
        let id=crypto.randomUUID();
        form.addEventListener('input',()=>{id=crypto.randomUUID();});
        formAction(form,async()=>{
            const charges=Object.fromEntries(Object.entries(components).map(([key,control])=>[key,Number(control.value)]));
            await api(base,{method:'POST',body:{id,reference:reference.value,charges,note:note.value}});
            await load();
            show('Partner invoice recorded.');
        });
        return form;
    }

    function decideForm(invoice){
        const form=node('form');
        const options=invoice.state==='approved'?['disputed']:['approved','disputed','rejected'].filter(value=>value!==invoice.state);
        const [action,state]=input('Invoice decision','select');
        state.replaceChildren(...options.map(value=>new Option(states[value],value)));
        const [reason,note]=input('Partner-visible decision note','textarea',{maxLength:1000});
        form.append(action,reason,node('button','Save invoice decision'));
        formAction(form,async()=>{
            await api(base+'/'+invoice.id+'/decision',{method:'POST',body:{state:state.value,note:note.value}});
            await load();
            show('Invoice decision recorded.');
        });
        return form;
    }

    function settlementForm(invoice){
        const form=node('form');
        const [type,kind]=input('Settlement record','select');
        kind.replaceChildren(...(invoice.balance_cents>0?[new Option('Record external payment','payment')]:[]),
            ...(invoice.credits_cents<invoice.total_cents?[new Option('Record credit note','credit')]:[]));
        const [sum,amount]=input('Amount (CAD cents)','number',{required:true,min:1,max:invoice.total_cents,step:1});
        const [transaction,reference]=input('Payment or credit note reference','text',{required:true,maxLength:100});
        const [date,effective]=input('Settlement date','date',{required:true,max:new Date().toISOString().slice(0,10)});
        const [remarks,note]=input('Partner-visible settlement note','textarea',{maxLength:1000});
        form.append(type,sum,transaction,date,remarks,node('button','Record settlement'));
        let id=crypto.randomUUID();
        form.addEventListener('input',()=>{id=crypto.randomUUID();});
        formAction(form,async()=>{
            await api(base+'/'+invoice.id+'/settlements',{method:'POST',body:{id,kind:kind.value,reference:reference.value,
                amount_cents:Number(amount.value),effective_on:effective.value,note:note.value}});
            await load();
            show('Settlement recorded.');
        });
        return form;
    }

    function transferForm(invoice,sources){
        const form=node('form');
        const [sourceLabel,source]=input('Credit from invoice','select',{required:true});
        source.replaceChildren(...sources.map(row=>new Option(row.reference+' · '+money(row.available_cents),row.id)));
        const [sum,amount]=input('Apply credit (CAD cents)','number',{required:true,min:1,step:1});
        const [remarks,note]=input('Partner-visible transfer note','textarea',{maxLength:1000});
        const updateLimit=()=>{amount.max=Math.min(invoice.balance_cents,sources.find(row=>row.id===source.value).available_cents);};
        updateLimit();
        form.append(sourceLabel,sum,remarks,node('button','Apply partner credit'));
        let id=crypto.randomUUID();
        form.addEventListener('input',()=>{id=crypto.randomUUID();updateLimit();});
        formAction(form,async()=>{
            await api(base+'/'+invoice.id+'/credit-transfers',{method:'POST',body:{
                id,source_invoice:source.value,amount_cents:Number(amount.value),note:note.value,
            }});
            await load();
            show('Partner credit applied.');
        });
        return form;
    }

    function invoiceRow(invoice,creditSources){
        const row=node('section');
        row.append(node('h4',invoice.reference),node('p',states[invoice.state]+' · '+money(invoice.total_cents)));
        const charges=node('ul');
        for(const [key,name] of Object.entries(chargeLabels)){
            if(invoice.charges[key])charges.append(node('li',name+' '+money(invoice.charges[key])));
        }
        row.append(charges);
        if(invoice.note)row.append(node('p',invoice.note));
        if(invoice.decision_note)row.append(node('p',invoice.decision_note));
        if(invoice.state==='approved'||invoice.entries.length){
            const balance=invoice.balance_cents<0?'Credit balance '+money(-invoice.balance_cents):'Outstanding '+money(invoice.balance_cents);
            row.append(node('p',balance+' · Paid '+money(invoice.payments_cents)+' · Credited '+money(invoice.credits_cents)));
        }
        if(invoice.entries.length){
            const entries=node('ul');
            for(const entry of invoice.entries){
                const type=entry.kind==='payment'?'Payment':'Credit note';
                entries.append(node('li',type+' '+money(entry.amount_cents)+' · '+entry.effective_on+' · '+entry.reference
                    +(entry.note?' · '+entry.note:'')));
            }
            row.append(entries);
        }
        for(const transfer of invoice.transfers??[]){
            const text=transfer.direction==='received'?'Credit received from ':'Credit applied to ';
            row.append(node('p',text+transfer.reference+' · '+money(transfer.amount_cents)+(transfer.note?' · '+transfer.note:'')));
        }
        const sources=creditSources.filter(source=>source.id!==invoice.id);
        if(staff&&invoice.state==='approved'&&invoice.balance_cents>0&&sources.length)row.append(transferForm(invoice,sources));
        if(staff&&invoice.state!=='rejected')row.append(decideForm(invoice));
        if(staff&&invoice.state==='approved'&&(invoice.balance_cents>0||invoice.credits_cents<invoice.total_cents)){
            row.append(settlementForm(invoice));
        }
        return row;
    }

    async function load(){
        const data=await api(base);
        body.replaceChildren();
        if(staff&&data.estimated_cents!==null){
            const approved=data.invoices.filter(invoice=>invoice.state==='approved');
            const actual=approved.reduce((sum,invoice)=>sum+invoice.total_cents-invoice.credits_cents,0);
            body.append(node('p','Estimated '+money(data.estimated_cents)+' · Approved expenses '+money(actual)));
        }
        if(!data.invoices.length)body.append(node('p','No partner invoices have been submitted.'));
        body.append(...data.invoices.map(invoice=>invoiceRow(invoice,data.credit_sources??[])),submitForm());
    }

    details.addEventListener('toggle',()=>{
        if(details.open)load().catch(error=>body.replaceChildren(node('p',error.message),button('Try again',load)));
    });
    return details;
}


export function financeHistory(base){
    const details=node('details');
    const body=node('div');
    const today = new Date().toISOString().slice(0, 10);
    const form = node('form');
    const [startLabel, start] = input('Statement start date (UTC)', 'date', { required: true, value: today.slice(0, 8) + '01', max: today });
    const [endLabel, end] = input('Statement end date (UTC)', 'date', { required: true, value: today, max: today });
    form.append(startLabel, endLabel, node('button', 'Download partner statement PDF'));
    formAction(form, () => downloadPdf(base + '/statement', { start: start.value, end: end.value }));
    details.append(node('summary','Partner financial history'),form,body);
    async function load(){
        const data=await api(base);
        body.replaceChildren(
            node('p','Approved expenses '+money(data.approved_expense_cents)+' ? Paid '+money(data.payments_cents)),
            node('p','Outstanding '+money(data.outstanding_cents)+' ? Disputed '+money(data.disputed_cents)+' ? Partner credit balance '+money(data.credit_balance_cents)),
        );
        const history=node('ul');
        for(const invoice of data.recent){
            history.append(node('li',invoice.reference+' ? '+states[invoice.state]+' ? '+money(invoice.total_cents)
                +' ? '+new Date(invoice.created_at).toLocaleDateString()));
        }
        if(data.recent.length)body.append(history);
    }
    details.addEventListener('toggle',()=>{
        if(details.open)load().catch(error=>body.replaceChildren(node('p',error.message),button('Try again',load)));
    });
    return details;
}
