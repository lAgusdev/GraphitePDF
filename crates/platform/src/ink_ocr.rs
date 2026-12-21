use windows::{
    Foundation::{Collections::IIterable, Point},
    UI::Input::Inking::{
        InkRecognitionTarget, InkRecognizerContainer, InkStrokeBuilder, InkStrokeContainer,
    },
};

/// Convierte trazos manuscritos `(x, y)` a texto usando el motor nativo de reconocimiento
/// de escritura a mano de Windows 11 (`Windows.UI.Input.Inking`), 100% offline.
pub fn recognize_handwriting(
    strokes: &[Vec<(f32, f32)>],
    prefer_spanish: bool,
) -> Result<String, String> {
    if strokes.is_empty() {
        return Err("No hay trazos manuscritos en esta página".to_string());
    }

    let container = InkStrokeContainer::new()
        .map_err(|e| format!("No se pudo inicializar InkStrokeContainer: {e}"))?;
    let recognizer = InkRecognizerContainer::new()
        .map_err(|e| format!("No se pudo inicializar InkRecognizerContainer: {e}"))?;
    let builder = InkStrokeBuilder::new()
        .map_err(|e| format!("No se pudo inicializar InkStrokeBuilder: {e}"))?;

    // Seleccionar reconocedor en español o inglés si está instalado en Windows
    if let Ok(recognizers) = recognizer.GetRecognizers() {
        let want = if prefer_spanish { "español" } else { "english" };
        let alt = if prefer_spanish { "spanish" } else { "inglés" };
        for r in recognizers {
            if let Ok(name) = r.Name() {
                let lower = name.to_string_lossy().to_lowercase();
                if lower.contains(want) || lower.contains(alt) {
                    let _ = recognizer.SetDefaultRecognizer(&r);
                    break;
                }
            }
        }
    }

    let mut added = 0usize;
    for stroke_pts in strokes {
        if stroke_pts.len() < 2 {
            continue;
        }
        let pts: Vec<Point> = stroke_pts
            .iter()
            .map(|&(x, y)| Point { X: x, Y: y })
            .collect();
        let iterable = IIterable::from(pts);
        if let Ok(ink_stroke) = builder.CreateStroke(&iterable)
            && container.AddStroke(&ink_stroke).is_ok()
        {
            added += 1;
        }
    }

    if added == 0 {
        return Err("No se encontraron trazos válidos para reconocer".to_string());
    }

    let results = recognizer
        .RecognizeAsync(&container, InkRecognitionTarget::All)
        .map_err(|e| format!("Error iniciando reconocimiento de escritura: {e}"))?
        .join()
        .map_err(|e| format!("Error en reconocimiento de escritura: {e}"))?;

    let mut words = Vec::new();
    for res in results {
        if let Ok(cands) = res.GetTextCandidates()
            && let Ok(first) = cands.GetAt(0)
        {
            let s = first.to_string_lossy();
            if !s.trim().is_empty() {
                words.push(s);
            }
        }
    }

    if words.is_empty() {
        Err("No se reconoció texto en los trazos".to_string())
    } else {
        Ok(words.join(" "))
    }
}
