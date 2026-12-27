macro_rules! input_steps {
    ($emit:ident) => {
        $emit! {
            enum InputAction { Bytes(usize), Terminal, Start, Wait }

            fn input_action(start:usize,len:usize,space:usize,terminal:bool,reading:bool)->InputAction {
                if start<len {
                    let left=len-start;
                    InputAction::Bytes(if left<space {left} else {space})
                } else if terminal {
                    InputAction::Terminal
                } else if reading {
                    InputAction::Wait
                } else {
                    InputAction::Start
                }
            }

            fn input_result<E>(result:Result<usize,E>)->(usize,Option<Result<(),E>>) {
                match result {
                    Ok(0)=>(0,Some(Ok(()))),
                    Ok(n)=>(n,None),
                    Err(error)=>(0,Some(Err(error))),
                }
            }
        }
    };
}
