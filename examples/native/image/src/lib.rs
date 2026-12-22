use rendrix_native::prelude::*;
#[rendrix_export]
async fn grayscale(data: NativeBuffer, task: Task<'_>) -> Result<NativeBuffer, NativeError> {
    use image::ImageEncoder;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data.0))
        .with_guessed_format()
        .map_err(|_| "invalid input")?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    reader.limits(limits);
    let pixels = reader.decode().map_err(|_| "invalid image")?.into_luma8();
    if task.cancelled() {
        return Err("cancelled".into());
    }
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            &pixels,
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::L8,
        )
        .map_err(|_| "PNG encoding failed")?;
    Ok(NativeBuffer(out))
}
#[rendrix_module]
fn initialize(m: &mut Module) {
    m.export(grayscale)
}
