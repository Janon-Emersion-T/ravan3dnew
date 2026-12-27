export const stages={
    issued:'Awaiting partner acceptance',accepted:'Accepted',preparation:'Manufacturing preparation',
    printing:'Printing',post_processing:'Post-processing',quality_check:'Quality inspection',
    rework:'Rework',packaging:'Packaging',ready:'Ready',completed:'Completed',
    dispatched:'Dispatched',delivered:'Delivered',dispatched_ravan:'In transit to Ravan3D',delivered_ravan:'Received by Ravan3D',
    rejected:'Rejected',cancelled:'Cancelled',
};

export function localDateInput(value){
    const date=new Date(value);
    return new Date(date.getTime()-date.getTimezoneOffset()*60000).toISOString().slice(0,16);
}
