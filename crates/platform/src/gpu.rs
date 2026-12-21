use windows::{
    Win32::{
        Foundation::{HMODULE, HWND},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::{
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
                ID3D11Device,
            },
            Dxgi::{
                Common::{DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                DXGI_PRESENT, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
                DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_SWAP_EFFECT_FLIP_DISCARD,
                DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIDevice1, IDXGIDevice3,
                IDXGIFactory2, IDXGISwapChain1,
            },
        },
    },
    core::Interface,
};

pub(crate) struct GpuContext {
    pub _d3d_device: ID3D11Device,
    pub dxgi_device: IDXGIDevice,
    pub swap_chain: IDXGISwapChain1,
}

impl GpuContext {
    pub fn new(hwnd: HWND, width: u32, height: u32) -> Result<Self, String> {
        // 1. Crear dispositivo Direct3D 11 con soporte BGRA (obligatorio para Direct2D)
        let mut d3d_device: Option<ID3D11Device> = None;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                None,
            )
        }
        .map_err(|e| format!("D3D11CreateDevice falló: {e}"))?;

        let d3d_device = d3d_device.ok_or("D3D11CreateDevice devolvió None")?;

        // 2. Obtener la interfaz DXGI (similar a QueryInterface en COM/C++)
        let dxgi_device: IDXGIDevice = d3d_device.cast().map_err(|e| e.to_string())?;
        // Un solo cuadro en cola: reduce la latencia percibida del lápiz
        if let Ok(dev1) = dxgi_device.cast::<IDXGIDevice1>() {
            unsafe {
                let _ = dev1.SetMaximumFrameLatency(1);
            }
        }
        let adapter = unsafe { dxgi_device.GetAdapter() }.map_err(|e| e.to_string())?;
        let factory: IDXGIFactory2 =
            unsafe { adapter.GetParent() }.map_err(|e| e.to_string())?;

        // 3. Crear el SwapChain de doble buffer (FLIP_DISCARD es el modelo moderno de Win11)
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width.max(1),
            Height: height.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };

        let swap_chain = unsafe { factory.CreateSwapChainForHwnd(&d3d_device, hwnd, &desc, None, None) }
            .map_err(|e| format!("CreateSwapChainForHwnd falló: {e}"))?;

        Ok(Self {
            _d3d_device: d3d_device,
            dxgi_device,
            swap_chain,
        })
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
        .map_err(|e| format!("ResizeBuffers falló: {e}"))
    }

    /// Presenta el cuadro sincronizado con VSync. Devuelve `false` si el dispositivo GPU se perdió.
    pub fn present(&self) -> bool {
        let hr = unsafe { self.swap_chain.Present(1, DXGI_PRESENT(0)) };
        !(hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET)
    }

    /// Devuelve memoria gráfica temporal al sistema (se llama al minimizar la ventana).
    pub fn trim(&self) {
        if let Ok(dev3) = self.dxgi_device.cast::<IDXGIDevice3>() {
            unsafe {
                dev3.Trim();
            }
        }
    }
}