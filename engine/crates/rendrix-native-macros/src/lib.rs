use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, FnArg, ItemFn, Pat, ReturnType, Type};

#[proc_macro_attribute]
pub fn rendrix_export(_: TokenStream, input: TokenStream) -> TokenStream {
    let f = parse_macro_input!(input as ItemFn);
    let name = &f.sig.ident;
    let mut schema = vec![];
    let mut args = vec![];
    let mut count = 0usize;
    for arg in &f.sig.inputs {
        let FnArg::Typed(a) = arg else {
            panic!("expected a free function")
        };
        let Pat::Ident(id) = &*a.pat else {
            panic!("use named arguments")
        };
        let id = &id.ident;
        let t = &a.ty;
        if matches!(&**t,Type::Path(p) if p.path.segments.last().unwrap().ident=="Task") {
            args.push(quote!(task.clone()));
            continue;
        }
        if matches!(&**t,Type::Reference(r) if matches!(&*r.elem,Type::Slice(s) if matches!(&*s.elem,Type::Path(p) if p.path.is_ident("u8"))))
        {
            let i = count;
            schema.push(quote!((stringify!(#id), String::from("Uint8Array"))));
            args.push(quote!({
                if !values.get(#i).is_some_and(|v|v.is_null()){return Err("expected a buffer".into())}
                bytes.take().ok_or("missing binary data")?
            }));
            count += 1;
            continue;
        }
        schema.push(quote!((stringify!(#id),<#t as ::rendrix_native::Wire>::ts())));
        let i = count;
        count += 1;
        args.push(quote!(<#t as ::rendrix_native::Wire>::decode(values.get(#i),&mut bytes)?));
    }
    let ReturnType::Type(_, ret) = &f.sig.output else {
        panic!("specify a return type, including -> ()")
    };
    let background = f.sig.asyncness.is_some();
    let mut call = quote!(#name(#(#args),*));
    if background {
        call = quote!(::rendrix_native::pollster::block_on(#call))
    }
    quote! {
        pub fn #name() -> ::rendrix_native::Export {
            #f
            ::rendrix_native::Export::new(
                stringify!(#name), vec![#(#schema),*],
                <#ret as ::rendrix_native::Output>::ts(), #background,
                |task, values, mut bytes| {
                    if values.len() > #count {
                        return Err(::rendrix_native::NativeError::from("too many arguments"))
                    }
                    ::rendrix_native::Output::encode(#call)
                }
            )
        }
    }
    .into()
}
#[proc_macro_attribute]
pub fn rendrix_module(_: TokenStream, input: TokenStream) -> TokenStream {
    let f = parse_macro_input!(input as ItemFn);
    let name = &f.sig.ident;
    quote! {
    #f
    #[cfg_attr(feature="dynamic",no_mangle)]
    /// # Safety
    /// Caller must follow the Rendrix ABI v1 request contract.
    pub unsafe extern "C" fn rendrix_module_v1(req:*mut ::rendrix_native::abi::Request)->i32{
    ::rendrix_native::dispatch(req,#name)
    }
    }
    .into()
}

/// Derive an inline TypeScript object for a named-field Serde record.
#[proc_macro_derive(NativeRecord)]
pub fn record(input: TokenStream) -> TokenStream {
    let item = parse_macro_input!(input as syn::ItemStruct);
    let name = &item.ident;
    let syn::Fields::Named(fields) = &item.fields else {
        return syn::Error::new_spanned(item, "NativeRecord requires named fields")
            .to_compile_error()
            .into();
    };
    let mut entries = Vec::new();
    for field in &fields.named {
        if field
            .attrs
            .iter()
            .chain(&item.attrs)
            .any(|a| a.path().is_ident("serde"))
        {
            return syn::Error::new_spanned(
                field,
                "NativeRecord expects default Serde field names and representation",
            )
            .to_compile_error()
            .into();
        }
        let key = field.ident.as_ref().unwrap().to_string();
        let t = &field.ty;
        entries.push(quote!(
            format!("{}: {}",#key,<#t as ::rendrix_native::Wire>::ts())
        ));
    }
    quote! {
        ::rendrix_native::native_type!(#name,format!("{{ {} }}",[#(#entries),*].join("; ")));
    }
    .into()
}
