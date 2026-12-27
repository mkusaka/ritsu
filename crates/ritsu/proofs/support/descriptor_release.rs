include!("../../src/position_steps.rs");
use vstd::simple_pptr::{PPtr,PointsTo as DescriptorRight};

macro_rules! descriptor_check {
    ($attach:item
     pub(crate) fn release_descriptor<F,B>($file:ident:F,$buffer:ident:B)->B {
        drop($close:ident);
        $ret:ident
    }) => {
        verus! {
            fn release_descriptor<F,B>($file:PPtr<F>,$buffer:B,Tracked(p):Tracked<DescriptorRight<F>>)
                ->(out:(F,B))
                requires p.pptr()==$file,p.is_init(),
                ensures out==(p.value(),$buffer),
            {
                let value=$close.into_inner(Tracked(p));
                (value,$ret)
            }
        }
    };
}
position_steps!(descriptor_check);
