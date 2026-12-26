macro_rules! pool_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn checkout<T>(pool:&mut Vec<T>)->Option<T>{pool.pop()}
            fn recycle<T>(pool:&mut Vec<T>, buffer:T) { pool.push(buffer); }
        }
    };
}
