use windows::{
    Win32::{
        Foundation::{HMODULE, HWND},
        Graphics::{
            Direct2D::Common::D2D1_COLOR_F,
            Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::{
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_FEATURE_D3D11_OPTIONS2,
                D3D11_FEATURE_DATA_D3D11_OPTIONS2, D3D11_SDK_VERSION, D3D11CreateDevice,
                ID3D11Device, ID3D11DeviceContext,
            },
            DirectComposition::{
                DCompositionCreateDevice2, DCompositionInkTrailPoint, IDCompositionDelegatedInkTrail,
                IDCompositionDesktopDevice, IDCompositionInkTrailDevice, IDCompositionTarget,
                IDCompositionVisual2,
            },
            Dxgi::{
                Common::{DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_PRESENT,
                DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
                DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIDevice1, IDXGIDevice3,
                IDXGIFactory2, IDXGISwapChain1,
            },
        },
    },
    core::Interface,
};

/// Árbol de DirectComposition: la ventana muestra el swap chain a través de un visual.
/// Es lo que permite que Windows dibuje la punta del trazo por su cuenta (tinta delegada).
struct Composition {
    device: IDCompositionDesktopDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual2,
}

/// Umbral de VRAM dedicada por debajo (o igual) del cual asumimos GPU integrada.
const INTEGRATED_VRAM_THRESHOLD: usize = 512 * 1024 * 1024;

pub(crate) struct GpuContext {
    pub _d3d_device: ID3D11Device,
    d3d_context: ID3D11DeviceContext,
    pub dxgi_device: IDXGIDevice,
    pub swap_chain: IDXGISwapChain1,
    /// `true` en GPUs integradas / UMA donde los recursos GPU consumen RAM compartida del sistema.
    pub shared_memory_gpu: bool,
    _composition: Option<Composition>,
    /// Rastro de tinta que compone el sistema (Windows 11 con GPU compatible).
    ink_trail: Option<IDCompositionDelegatedInkTrail>,
}

impl GpuContext {
    pub fn new(hwnd: HWND, width: u32, height: u32) -> Result<Self, String> {
        // 1. Crear dispositivo Direct3D 11. Sin GPU utilizable (sin driver, máquina virtual,
        // escritorio remoto) se dibuja por software con WARP en vez de no abrir
        let (d3d_device, d3d_context) = Self::create_device(D3D_DRIVER_TYPE_HARDWARE)
            .or_else(|e| Self::create_device(D3D_DRIVER_TYPE_WARP).map_err(|_| e))?;

        // Detecta GPUs con arquitectura de memoria unificada (Intel UHD/Iris, AMD APU, ARM)
        let mut opts2 = D3D11_FEATURE_DATA_D3D11_OPTIONS2::default();
        let is_uma = unsafe {
            d3d_device.CheckFeatureSupport(
                D3D11_FEATURE_D3D11_OPTIONS2,
                &mut opts2 as *mut _ as *mut _,
                std::mem::size_of::<D3D11_FEATURE_DATA_D3D11_OPTIONS2>() as u32,
            )
        }
        .is_ok()
            && opts2.UnifiedMemoryArchitecture.as_bool();

        // 2. Obtener la interfaz DXGI (similar a QueryInterface en COM/C++)
        let dxgi_device: IDXGIDevice = d3d_device.cast().map_err(|e| e.to_string())?;
        // Un solo cuadro en cola: reduce la latencia percibida del lápiz
        if let Ok(dev1) = dxgi_device.cast::<IDXGIDevice1>() {
            unsafe {
                let _ = dev1.SetMaximumFrameLatency(1);
            }
        }
        let adapter = unsafe { dxgi_device.GetAdapter() }.map_err(|e| e.to_string())?;
        let shared_memory_gpu = is_uma
            || unsafe { adapter.GetDesc() }
                .map(|d| d.DedicatedVideoMemory <= INTEGRATED_VRAM_THRESHOLD)
                .unwrap_or(false);
        let factory: IDXGIFactory2 =
            unsafe { adapter.GetParent() }.map_err(|e| e.to_string())?;

        // 3. Preferimos DirectComposition (habilita la tinta delegada); si falla, swap chain clásico
        if let Some((swap_chain, composition, ink_trail)) =
            Self::create_composition(hwnd, &d3d_device, &dxgi_device, &factory, width, height)
        {
            return Ok(Self {
                _d3d_device: d3d_device,
                d3d_context,
                dxgi_device,
                swap_chain,
                shared_memory_gpu,
                _composition: Some(composition),
                ink_trail,
            });
        }

        let desc = Self::swap_chain_desc(width, height, DXGI_SWAP_EFFECT_FLIP_DISCARD);
        let swap_chain = unsafe { factory.CreateSwapChainForHwnd(&d3d_device, hwnd, &desc, None, None) }
            .map_err(|e| format!("CreateSwapChainForHwnd falló: {e}"))?;

        Ok(Self {
            _d3d_device: d3d_device,
            d3d_context,
            dxgi_device,
            swap_chain,
            shared_memory_gpu,
            _composition: None,
            ink_trail: None,
        })
    }

    /// Dispositivo con soporte BGRA (obligatorio para Direct2D).
    fn create_device(kind: D3D_DRIVER_TYPE) -> Result<(ID3D11Device, ID3D11DeviceContext), String> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .map_err(|e| format!("D3D11CreateDevice falló: {e}"))?;
        Ok((
            device.ok_or("D3D11CreateDevice devolvió None")?,
            context.ok_or("D3D11CreateDevice no devolvió contexto")?,
        ))
    }

    fn swap_chain_desc(
        width: u32,
        height: u32,
        effect: windows::Win32::Graphics::Dxgi::DXGI_SWAP_EFFECT,
    ) -> DXGI_SWAP_CHAIN_DESC1 {
        DXGI_SWAP_CHAIN_DESC1 {
            Width: width.max(1),
            Height: height.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: effect,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        }
    }

    fn create_composition(
        hwnd: HWND,
        d3d_device: &ID3D11Device,
        dxgi_device: &IDXGIDevice,
        factory: &IDXGIFactory2,
        width: u32,
        height: u32,
    ) -> Option<(IDXGISwapChain1, Composition, Option<IDCompositionDelegatedInkTrail>)> {
        unsafe {
            let desc = Self::swap_chain_desc(width, height, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL);
            let swap_chain = factory.CreateSwapChainForComposition(d3d_device, &desc, None).ok()?;
            let device: IDCompositionDesktopDevice = DCompositionCreateDevice2(dxgi_device).ok()?;
            let target = device.CreateTargetForHwnd(hwnd, true).ok()?;
            let visual = device.CreateVisual().ok()?;
            visual.SetContent(&swap_chain).ok()?;
            target.SetRoot(&visual).ok()?;

            // Solo existe en Windows 11 (22H2+) con controladores compatibles
            let ink_trail = device
                .cast::<IDCompositionInkTrailDevice>()
                .ok()
                .and_then(|d| d.CreateDelegatedInkTrailForSwapChain(&swap_chain).ok());

            device.Commit().ok()?;
            Some((swap_chain, Composition { device, _target: target, _visual: visual }, ink_trail))
        }
    }

    pub fn resize(&self, width: u32, height: u32) -> Result<(), String> {
        unsafe {
            self.swap_chain.ResizeBuffers(
                0,
                width.max(1),
                height.max(1),
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            )
        }
        .map_err(|e| format!("ResizeBuffers falló: {e}"))?;
        if let Some(c) = &self._composition {
            unsafe {
                let _ = c.device.Commit();
            }
        }
        Ok(())
    }

    /// Presenta el cuadro sincronizado con VSync. Devuelve `false` si el dispositivo GPU se perdió.
    pub fn present(&self) -> bool {
        let hr = unsafe { self.swap_chain.Present(1, DXGI_PRESENT(0)) };
        !(hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET)
    }

    /// Vacía comandos pendientes y devuelve memoria gráfica temporal al sistema operativo.
    pub fn trim(&self) {
        unsafe {
            self.d3d_context.Flush();
        }
        if let Ok(dev3) = self.dxgi_device.cast::<IDXGIDevice3>() {
            unsafe {
                dev3.Trim();
            }
        }
    }

    /// Suelta el árbol de composición (hay que hacerlo antes de crear otro para la misma ventana).
    pub fn release_composition(&mut self) {
        self.ink_trail = None;
        self._composition = None;
    }

    pub fn has_ink_trail(&self) -> bool {
        self.ink_trail.is_some()
    }

    /// Empieza un rastro nuevo del color del trazo. `false` si el sistema no lo soporta.
    pub fn ink_trail_start(&self, rgb: u32, alpha: f32) -> bool {
        let Some(trail) = &self.ink_trail else { return false };
        let color = D2D1_COLOR_F {
            r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
            g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
            b: (rgb & 0xFF) as f32 / 255.0,
            a: alpha,
        };
        unsafe { trail.StartNewTrail(&color).is_ok() }
    }

    /// Agrega puntos (píxeles físicos del área cliente). Devuelve la generación para retirarlos luego.
    pub fn ink_trail_add(&self, points: &[(f32, f32, f32)]) -> Option<u32> {
        let trail = self.ink_trail.as_ref()?;
        if points.is_empty() {
            return None;
        }
        let pts: Vec<DCompositionInkTrailPoint> = points
            .iter()
            .map(|&(x, y, radius)| DCompositionInkTrailPoint { x, y, radius })
            .collect();
        unsafe { trail.AddTrailPoints(&pts).ok() }
    }

    /// Quita del rastro los puntos hasta `generation`: la app ya los dibujó en el cuadro presentado.
    pub fn ink_trail_remove(&self, generation: u32) {
        if let Some(trail) = &self.ink_trail {
            unsafe {
                let _ = trail.RemoveTrailPoints(generation);
            }
        }
    }
}
