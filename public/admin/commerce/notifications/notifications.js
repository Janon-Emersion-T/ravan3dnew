import { $, api, formAction, input, node, show } from '/studio/ui.js';

const root='/api/admin/notifications';
const titles={order_paid:'Payment confirmed',order_fulfilled:'Order fulfilled',
    refund_confirmed:'Refund confirmed',production_updated:'Production update',
    partner_assignment:'Partner assignment',partner_message:'Partner message'};

function template(row){
    const form=node('form');
    const [name,subject]=input('Email subject','text',{required:true,maxLength:120,value:row.subject});
    const [message,body]=input('Message','textarea',{required:true,maxLength:800,value:row.body});
    const [visibility,enabled]=input('Enable website notice','checkbox',{checked:row.enabled});
    const [delivery,email]=input('Enable email for recipients who opted in','checkbox',{checked:row.email_enabled});
    form.append(node('h3',titles[row.event]??row.event),name,message,visibility,delivery,node('button','Save template'));
    formAction(form,async()=>{
        await api(root+'/templates',{method:'POST',body:{event:row.event,subject:subject.value,body:body.value,
            enabled:enabled.checked,email_enabled:email.checked}});
        show('Notification template saved.');
    });
    return form;
}

async function load(){
    const [templates,status]=await Promise.all([api(root+'/templates'),api(root+'/email-status')]);
    $('templates').replaceChildren(...templates.map(template));
    $('email-status').textContent=status.queued+' pending · '+status.sent+' sent · '+status.failed+' failed after retries'
        +(status.latest_failure?' · Most recent failure '+new Date(status.latest_failure).toLocaleString():'');
}
load().catch(error=>show(error.message,true));
