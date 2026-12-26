macro_rules! delimiter_steps {
    ($emit:ident) => {
        $emit! {
            fn scan_record(chunk:&[u8], delimiter:u8)->(usize,bool) {
                let mut i=0usize;
                while chunk.len()-i>=8 {
                    if (chunk[i]==delimiter) | (chunk[i+1]==delimiter)
                       | (chunk[i+2]==delimiter) | (chunk[i+3]==delimiter)
                       | (chunk[i+4]==delimiter) | (chunk[i+5]==delimiter)
                       | (chunk[i+6]==delimiter) | (chunk[i+7]==delimiter) {
                        break;
                    }
                    i+=8;
                }
                while i<chunk.len() {
                    if chunk[i]==delimiter { return (i+1,true); }
                    i+=1;
                }
                (i,false)
            }
            fn append_record(dst:&mut Vec<u8>,part:&[u8]){
                dst.extend_from_slice(part);
            }
        }
    };
}
