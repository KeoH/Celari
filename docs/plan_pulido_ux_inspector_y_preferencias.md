# Plan de Pulido UX — Inspector Derecho, Preferencias y Escenario

**Rama:** `feat/ux-polish` (apilada sobre `feat/drawing-phase-7`, commit base `d862d6d`)
**Estado:** Planificación lista para ejecutar en la próxima sesión.

---

## Objetivo y contexto

Tras completar las **7 fases de paridad de dibujo** respecto a Adobe Animate (rotación/flip, portapapeles, rejilla/reglas/guías, motor booleano `i_overlay`, borrador escultórico, tableta y pinceles caligráficos, Pluma/Lazo/Cuentagotas/Bote de Tinta, perfiles de anchura y degradados interactivos, Polystar/arcos/texto vectorial/edición de símbolos in-situ/SVG, *Merge Drawing* DCEL y confirmación al cerrar con cambios sin guardar), el motor es sólido, pero la **experiencia de uso** presenta tres cuellos de botella claros:

1. **Inspector derecho (`crates/celaryr-app/src/inspector.rs`)**: columna estrecha de `264 px` con >1000 px de controles apilados a la vez, glifos Unicode crudos desalineados, abreviaturas recortadas (`Discont.`, `Línea→Rell.`, `Rell. sel.`), `BlendMode` sin traducir (`format!("{mode:?}")`), parámetros fijos en `Expandir +4`/`Contraer -4`, sin `W/H` ni `Skew` en Transformación, y caja de texto libre para fuentes.
2. **Preferencias (`crates/celaryr-app/src/app.rs`, `i18n.rs`)**: `AppPreferences` solo persiste `language` en `preferences.json`; ni siquiera recuerda el tema (`GrafitoSuave` / `ModoClaroNeutro`). El diálogo de configuración es demasiado básico.
3. **Interacción en el escenario (`crates/celaryr-app/src/stage.rs`, `tools.rs`)**: faltan cursores contextuales, diferenciación visual *Merge* vs *Object Drawing* (y doble clic *Merge*), contexto padre atenuado al editar símbolos in-situ, edición de texto inline, barra de estado inferior compacta y una barra izquierda sin scroll en portátiles.

---

## Orden de ejecución recomendado

**UX-2 (Preferencias) → UX-1 (Inspector Derecho) → UX-3 (Escenario y Toolbar)**

Motivo: `UX-2` establece `AppPreferences` completo (tema, escala UI, estado de acordeones/ancho del inspector, valores por defecto de dibujo/escenario/animación) para que `UX-1` y `UX-3` consuman y persistan esas preferencias directamente sin retrabajo.

---

## Subfase UX-1 — Rediseño del Inspector Derecho

**Archivos afectados:**
- `crates/celaryr-app/src/inspector.rs`
- `crates/celaryr-app/src/icons.rs`
- `crates/celaryr-vector/src/text.rs` (añadir `list_system_font_families`)
- `crates/celaryr-vector/src/lib.rs` (re-exportar)
- `crates/celaryr-app/src/app.rs` (ancho configurable del panel derecho y sincronización con preferencias)

### 1.1 Sub-pestañas contextuales en *Propiedades*
Dentro de la pestaña principal `Propiedades` (frente a `Biblioteca`), introducir una barra segmentada compacta con 4 vistas:

```text
[ Propiedades | Biblioteca ]
[ Objeto | Herramienta | Capa | Doc ]
```

- **Ancho del panel derecho:** subir el valor por defecto de `264 px` a `288 px` (rango redimensionable `276–360 px` en `SidePanel::right`).
- **Auto-selección inteligente (no intrusiva):**
  - Al seleccionar un elemento nuevo en el escenario → sugerir/enfocar `Objeto` solo si no se fijó manualmente otra sub-pestaña.
  - Al activar una herramienta de creación sin selección → enfocar `Herramienta`.
  - Mantener `Capa` y `Doc` a un clic en cualquier momento.

### 1.2 Acordeones colapsables con estado persistido
Reemplazar la lista vertical plana de `SELECCIÓN` por `CollapsingHeader` estilizados (o helper `collapsible_section_card`) cuyo estado abierto/cerrado se guarde en `InspectorPanel` y `AppPreferences`:

| Sección | Abierta por defecto | Contenido |
|---|---|---|
| **Estilo** (`Style`) | Sí | Relleno (`Sólido / Lineal / Radial` + `paint_gradient_editor`), Trazo, grosor, remate/unión, chips visuales de guiones y perfiles, `Edit handles (F)` / `Width Tool (U)` |
| **Transformación** (`Transform`) | Sí | `X/Y`, `W/H` en px con candado de proporción (`🔒`), `Escala %`, `Rotación °`, `Sesgo X/Y °`, `Pivote` colapsable |
| **Alinear y Orden** (`Align & Order`) | No (1 clic) | Orden Z (4 botones icono), Agrupar/Desagrupar, Alinear (6 iconos + `Escenario`), Distribuir (solo visible si `selected_ids.len() >= 3`), Voltear H/V |
| **Trazo y Booleanas** (`Path & Boolean`) | No (1 clic) | `Suavizar` (slider de fuerza), `Enderezar`, `Optimizar` (slider de tolerancia), `Líneas→Relleno`, `Expandir / Contraer` (con `DragValue` editable en px en vez de `±4` fijo), Booleanas (solo si `sel_vec_count >= 2`) |
| **Segmentos** (`Segments`) | No (solo si hay segmentos con override o `selected_segment.is_some()`) | Editor por segmento con reset y toggle transparente |

### 1.3 Iconos vectoriales en `crates/celaryr-app/src/icons.rs`
Sustituir todos los caracteres Unicode crudos (`⇤ ↔ ⇥ ⇡ ↕ ⇣ ⋮H ⋯V ↑↑ ↑ ↓ ↓↓ ⇄`) por funciones de pintura vectorial uniformes (`14–16 px`, trazo `1.3 px`, alineación exacta al píxel):
- **Orden Z:** `paint_bring_to_front_icon`, `paint_bring_forward_icon`, `paint_send_backward_icon`, `paint_send_to_back_icon`.
- **Alinear:** `paint_align_left_icon`, `paint_align_center_h_icon`, `paint_align_right_icon`, `paint_align_top_icon`, `paint_align_center_v_icon`, `paint_align_bottom_icon`.
- **Distribuir:** `paint_distribute_h_icon`, `paint_distribute_v_icon`.
- **Voltear e Intercambiar:** `paint_flip_h_icon`, `paint_flip_v_icon`, `paint_swap_colors_icon`.
- **Booleanas:** `paint_bool_union_icon`, `paint_bool_difference_icon`, `paint_bool_intersect_icon`, `paint_bool_xor_icon`.

### 1.4 Chips visuales, traducciones y controles paramétricos
- **Helper `blend_mode_label(mode: BlendMode, lang: Language) -> &'static str`:** eliminar los `format!("{mode:?}")` en inglés (`inspector.rs` líneas ~2095 y ~2318) y traducir todos los modos (`Normal`, `Multiplicar`, `Trama`, `Añadir`, `Superponer`, `Oscurecer`, `Aclarar`, etc.).
- **Chips visuales de Guiones (`paint_dash_presets`):** dibujar el patrón real (línea continua, discontinua, punteada, guion-punto) dentro de rectángulos `46 × 22 px` con borde `accent` en el seleccionado. Eliminar la abreviatura `Discont.`.
- **Chips visuales de Perfil de anchura (`paint_width_profile_presets`):** dibujar una mini-cinta rellena con el perfil real (uniforme, huso, punta fin, punta inicio) en `46 × 22 px`.
- **Etiquetas completas (sin recortes):** aprovechar el nuevo ancho (`288 px`) y tooltips para reemplazar `Línea→Rell.`, `Rell. sel.`, `Quitar pto`.
- **Parámetros editables en `Path & Boolean`:** añadir estado en `InspectorPanel`:
  - `pub offset_amount_px: f64` (default `4.0`, rango `-64.0..=64.0`).
  - `pub smooth_strength: f64` (default `0.55`, rango `0.05..=1.0`).
  - `pub optimize_tolerance: f64` (default `1.5`, rango `0.25..=10.0`).
- **Botón `Distribuir` y `Booleanas`:** ocultar o colapsar cuando `selected_ids.len() < 3` / `sel_vec_count < 2` para reducir ruido visual.
- **Párrafos largos de ayuda:** eliminar los bloques de texto de 2–3 líneas de las tarjetas de `Herramienta` y moverlos a `.on_hover_text(...)` y a la barra de estado inferior del escenario (UX-3).

### 1.5 Transformación completa (`X/Y`, `W/H`, `Escala %`, `Rotación`, `Skew`, `Pivote`)
- Calcular `world_bb = element_world_bbox(el, project)` y `local_bb = element_local_bbox(el, project)`.
- Mostrar filas limpias en `egui::Grid`:
  - `X / Y` (`px`)
  - `W / H` (`px`) con botón candado `lock_transform_aspect` (al editar `W` o `H`, ajustar `tr.scale_x` / `tr.scale_y` proporcionalmente usando `local_bb.width()/height()`)
  - `Escala` (`%` en lugar de factor crudo `1.00`)
  - `Rotación` (`°`)
  - `Sesgo X / Y` (`Skew`, en grados: `tr.skew_x.atan().to_degrees()`)
  - `Pivote` dentro de un sub-acordeón colapsado por defecto.

### 1.6 Selector desplegable de fuentes del sistema
- En `crates/celaryr-vector/src/text.rs`:
  ```rust
  pub fn list_system_font_families() -> Vec<String>
  ```
  Iterar `font_registry().collection.family_names()`, ordenar alfabéticamente y deduplicar (con fallback `["Sans", "Serif", "Monospace"]` si no hay fuentes de sistema).
- Cachear `system_fonts: Option<Vec<String>>` en `InspectorPanel` (cargar bajo demanda al abrir la vista de `TextElement` o `ToolKind::Text`).
- Sustituir el `text_edit_singleline` libre por un `egui::ComboBox` buscable con las familias reales + chips rápidos (`Sans`, `Serif`, `Monospace`).

### Criterios de aceptación (UX-1)
- Ninguna tarjeta del inspector supera `~480 px` en un estado típico de selección simple (1 forma).
- Cero usos de `format!("{mode:?}")` para `BlendMode`.
- Cero caracteres Unicode de flecha/alineación en botones de *Orden Z*, *Alinear*, *Distribuir*, *Voltear* o *Intercambiar*.
- Editar `W/H` o `Sesgo` en el Inspector actualiza el elemento con soporte completo de Undo/Redo (`UpdateElementTransformCommand`).
- El desplegable de fuentes muestra fuentes reales instaladas en el sistema.

---

## Subfase UX-2 — Preferencias Completas y Persistidas

**Archivos afectados:**
- `crates/celaryr-app/src/theme.rs` (`Serialize, Deserialize` en `ThemeMode`)
- `crates/celaryr-app/src/i18n.rs` (o extraer nuevo módulo `crates/celaryr-app/src/preferences.rs` y re-exportar desde `i18n.rs`)
- `crates/celaryr-app/src/app.rs` (carga/guardado automático de preferencias, aplicación al arrancar y rediseño de `show_settings_dialog`)
- `crates/celaryr-app/src/tablet.rs` (`Serialize, Deserialize` en `TabletSettings` y `PressureCurve` si aún no lo derivan)
- `crates/celaryr-app/src/tools.rs` (aplicar defaults al inicializar)
- `crates/celaryr-app/src/stage.rs` (leer `invert_zoom_wheel` y `snap_tolerance_px`)

### 2.1 Esquema ampliado de `AppPreferences` (100% retrocompatible)
Todos los campos nuevos llevan `#[serde(default)]` para que cualquier `preferences.json` antiguo (que solo tenía `{"language":"Spanish"}`) cargue sin errores:

```rust
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppPreferences {
    // 1. General e Interfaz
    pub language: Language,
    pub theme_mode: ThemeMode,
    pub ui_scale: f32,                      // 0.90..=1.30 (default 1.0)
    pub inspector_width: f32,               // 276.0..=360.0 (default 288.0)
    pub remember_panels: bool,              // default true
    pub show_toolbar: bool,
    pub show_timeline: bool,
    pub show_properties: bool,
    pub show_library: bool,
    pub undo_limit: usize,                  // 50..=1000 (default 200)
    pub autosave_interval_secs: u64,        // 0 = off, 30..=600 (default 120)
    pub default_projects_dir: Option<PathBuf>,

    // 2. Dibujo y Tableta
    pub default_object_drawing: bool,       // default false (Merge Drawing)
    pub tablet_curve: PressureCurve,
    pub tablet_min_pressure: f32,
    pub tablet_max_pressure: f32,
    pub tablet_use_tilt: bool,
    pub tablet_auto_eraser_tip: bool,
    pub default_pencil_smoothing: f64,      // 0.0..=0.95
    pub default_pencil_auto_close: bool,
    pub default_pencil_close_dist: f64,
    pub default_brush_smoothing: f64,

    // 3. Escenario y Ajuste
    pub default_grid_size: f64,             // default 32.0
    pub show_grid_on_start: bool,           // default false
    pub show_rulers_on_start: bool,         // default false
    pub snap_to_grid_on_start: bool,        // default false
    pub snap_to_guides_on_start: bool,      // default true
    pub snap_to_objects_on_start: bool,     // default true
    pub snap_to_stage_on_start: bool,       // default true
    pub snap_tolerance_px: f64,             // 2.0..=24.0 (default 8.0)
    pub invert_zoom_wheel: bool,            // default false
    pub clip_to_stage_on_start: bool,       // default false

    // 4. Animación y Papel Cebolla
    pub default_new_width: u32,             // default 1920
    pub default_new_height: u32,            // default 1080
    pub default_new_fps_num: u32,           // default 24
    pub default_new_fps_den: u32,           // default 1
    pub onion_prev_frames: u32,             // default 2
    pub onion_next_frames: u32,             // default 2
    pub onion_base_opacity: f32,            // default 0.35
    pub onion_outlines_only: bool,          // default false
    pub onion_prev_rgb: [u8; 3],            // default [0xE0, 0x5A, 0x6D]
    pub onion_next_rgb: [u8; 3],            // default [0x34, 0xB3, 0x8A]

    // 5. Rendimiento y Exportación
    pub prefer_gpu: bool,                   // default true
    pub ffmpeg_path: Option<PathBuf>,
    pub default_export_format: String,      // "mp4" | "webm" | "png-seq"
    pub default_export_transparent_png: bool,

    // 6. Estado de acordeones del Inspector
    pub inspector_sections: InspectorSectionsState,
}
```

- Aplicar `prefs` al arrancar `CelaryrApp::new(...)` y guardar con `save_preferences` de forma atómica (o con debounce si cambia un slider) cada vez que se modifica una preferencia en la ventana.
- Aplicar `ui_scale` mediante `ctx.set_zoom_factor(self.prefs.ui_scale)` (solo cuando cambia, con rango seguro `0.9..=1.3`).
- Al cambiar `theme_mode` desde menú o diálogo, persistir inmediatamente en `preferences.json`.

### 2.2 Rediseño de `show_settings_dialog` (ventana de 2 columnas)
Tamaño aproximado: `660 × 460 px`, centrada, no colapsable, con barra lateral izquierda (`156 px`) y área scrollable derecha:

1. **General:** Tema (`Grafito Suave` / `Modo Claro Neutro`), Idioma, Escala de interfaz (`90%–130%`), Paneles visibles + *Restablecer diseño*, Límite de historial Undo, Intervalo de autoguardado/recuperación, Carpeta por defecto.
2. **Dibujo y Tableta:** Modo por defecto (*Merge* / *Object*), Curva de presión (`Suave / Lineal / Firme`) con mini-gráfica visual, Rango de presión, Inclinación para ángulo de plumín, Auto-borrador con punta trasera, Suavizado y auto-cierre por defecto de Lápiz y Pincel.
3. **Escenario:** Tamaño de rejilla por defecto, Visibilidad inicial de rejilla/reglas/recorte al escenario, Opciones de ajuste (*snap*) y tolerancia en px, Invertir rueda del zoom.
4. **Animación:** Resolución y FPS por defecto para nuevos proyectos, Configuración completa de *Onion Skin* (frames antes/después, opacidad, solo contornos, selectores de color anterior/siguiente).
5. **Rendimiento:** Motor gráfico (`GPU (wgpu)` vs `CPU (vello_cpu)`, avisando si requiere reiniciar), Ruta manual de `ffmpeg` con botón *Examinar...* y comprobación de disponibilidad, Formato de exportación por defecto.
6. **Atajos:** Tabla buscable (`filtro de texto`) agrupada en *Herramientas*, *Selección y Edición*, *Trazos y Símbolos*, *Línea de Tiempo*, *Vista y Archivo* — generada desde una fuente única en `shortcuts.rs` para evitar discrepancias.

Pie de la ventana: `[ Restablecer valores por defecto ]` a la izquierda y `[ Cerrar ]` a la derecha.

### Criterios de aceptación (UX-2)
- Cambiar tema, idioma, escala UI, modo de dibujo por defecto o ajustes de *Onion Skin*, cerrar la app y volver a abrirla mantiene exactamente la misma configuración.
- Un `preferences.json` legado que solo contiene `{"language":"Spanish"}` carga sin panic ni errores.
- El buscador de la pestaña *Atajos* filtra en vivo por acción o tecla (p. ej. `"J"`, `"degradado"`, `"Ctrl+B"`).

---

## Subfase UX-3 — Pulido del Escenario y Barra de Herramientas

**Archivos afectados:**
- `crates/celaryr-app/src/stage.rs`
- `crates/celaryr-app/src/tools.rs`
- `crates/celaryr-app/src/app.rs`

### 3.1 Cursores contextuales en el escenario
Usar `ctx.set_cursor_icon(...)` y pequeños indicadores junto al puntero cuando proceda:
- **`Selection (V)`:** sobre curva no seleccionada → icono/badge de arco curvo; sobre vértice → esquina; sobre objeto seleccionado → `CursorIcon::Move` / `Grab`.
- **`FreeTransform (Q)`:** esquina → `ResizeNwSe`/`ResizeNeSw`; borde medio → `ResizeHorizontal`/`ResizeVertical`; borde de sesgo → `ResizeColumn` o badge `Skew`; tirador de rotación → `Alias` / badge circular; pivote → `Crosshair`.
- **`GradientTransform (F)` y `WidthTool (U)`:** `Grab` sobre tiradores, `Crosshair` al añadir nuevo punto de anchura.
- **`Pen (P)`:** conservar los cues actuales de cierre/nodo con cursor `Crosshair`.
- **`Space` / Pan y `Shift+Space` / Rotar vista:** `Grab` / `Grabbing`.

### 3.2 Diferenciación visual *Merge* vs *Object Drawing* + doble clic *Merge*
- En `paint_tool_overlays` (`stage.rs`):
  - **Object Drawing / Símbolos / Grupos:** contorno rectangular sólido de color `accent` (como hasta ahora).
  - **Merge Drawing (`!group.is_drawing_object && group.shapes.len() == 1`):** contorno/trama sutil punteada (overlay translúcido o líneas diagonales suaves en el relleno seleccionado y línea discontinua sobre el trazo seleccionado), replicando la lectura inmediata de Adobe Animate.
- **Doble clic *Merge* en `Selection (V)`:**
  - Doble clic sobre un **borde/trazo** → seleccionar toda la cadena de bordes conectados en el mismo plano (BFS sobre extremos coincidentes).
  - Doble clic sobre un **relleno** → seleccionar el relleno más todos los trazos cuyo camino toque su contorno.

### 3.3 Contexto del escenario padre atenuado en edición de símbolos in-situ
- Cuando `self.is_editing_symbol()` es `true`:
  - Renderizar en `StageViewport` la escena padre (usando `entry.return_scene_idx`, `entry.return_frame`) transformada por la inversa de `entry.instance_transform` con una opacidad baja (`~25%`) detrás de la escena scratch del símbolo.
  - Opcional: toggle compacto *"Contexto"* en la barra breadcrumb del símbolo para activarlo/desactivarlo.

### 3.4 Edición de texto inline sobre el escenario
- Al crear un `DisplayElement::Text` con `T` o hacer doble clic con `V` sobre uno existente:
  - Abrir un `egui::Area` flotante posicionado sobre `stage_to_screen(transform.x, transform.y)` con `TextEdit::multiline` auto-enfocado.
  - Confirmar con `Ctrl+Enter` o clic fuera (despacha `UpdateTextElementCommand`); cancelar con `Esc`.

### 3.5 Barra de estado inferior compacta del escenario
Franja fija de `24 px` al pie de la pestaña `Stage` con:
- **Izquierda:** Pista de 1 línea dependiente de la herramienta activa y la tecla modificadora (`Alt`, `Shift`, `Esc`).
- **Derecha:** Controles rápidos compactos:
  - Botón `Mrg / Obj (J)`
  - Toggle `Rejilla`
  - Botón de rotación (`0°` / reset) y `Flip H`
  - Selector/menú de Zoom (`Ajustar`, `50%`, `100%`, `200%`, valor actual editable)

### 3.6 Barra izquierda compacta (sin scroll en portátiles)
- Ofrecer en `show_toolbar` una disposición de **2 columnas compactas** (`68 px` total) o agrupar herramientas afines (`Rectangle / Oval / Polystar`, `Pencil / Brush`) con indicador de esquina y submenú contextual, asegurando que las 18 herramientas + `Mrg/Obj` quepan verticalmente en pantallas de `720 px` de alto sin barra de scroll.

### Criterios de aceptación (UX-3)
- En `Selection (V)` y `FreeTransform (Q)`, el cursor/indicador cambia claramente según el tirador bajo el ratón.
- Al editar un símbolo in-situ se distingue el escenario padre atenuado alineado con la instancia.
- La barra izquierda muestra todas las herramientas sin scroll en `1280 × 720`.
- La barra inferior del escenario muestra Zoom, Rejilla, `Mrg/Obj` y la pista contextual de la herramienta activa.

---

## Pruebas y verificación previstas

### Nuevos tests sugeridos
- **`crates/celaryr-app/src/tests.rs`:**
  - `preferences_legacy_json_loads_with_defaults_and_full_roundtrip`
  - `preferences_persist_theme_ui_scale_and_drawing_defaults`
  - `inspector_transform_wh_aspect_lock_and_skew_update_with_undo`
  - `blend_mode_label_returns_localized_strings_for_all_variants`
  - `merge_selection_double_click_selects_connected_edges`
  - `shortcuts_catalog_search_filters_by_action_and_key`
- **`crates/celaryr-vector/tests/vector_tests.rs`:**
  - `list_system_font_families_returns_non_empty_sorted_unique_list`

### Comandos de verificación (al cerrar cada subfase)
```bash
cargo test --workspace
cargo check --workspace --all-targets
cargo run -p celaryr-app -- --smoke-test
```

> **Nota del entorno:** `cargo-clippy` no está instalado en este entorno; usar `cargo check --workspace --all-targets` para verificar 0 errores y 0 warnings.

---

## Checklist para arrancar la próxima sesión

1. Verificar rama activa: `git branch --show-current` → `feat/ux-polish`.
2. Empezar por **UX-2** (`AppPreferences` + `ThemeMode` serde + `show_settings_dialog` de 2 columnas + tests).
3. Continuar con **UX-1** (`inspector.rs` con sub-pestañas + acordeones + iconos vectoriales en `icons.rs` + chips visuales + `list_system_font_families`).
4. Cerrar con **UX-3** (cursores contextuales, doble clic/trama *Merge*, fondo padre atenuado en símbolos, texto inline, barra inferior del escenario y barra izquierda de 2 columnas).
5. Hacer un commit limpio por subfase en `feat/ux-polish` (o ramas apiladas `feat/ux-polish-1`, `2`, `3` si se prefiere).
