//! Media source COM que FrameServer activa dentro de su propio proceso.
//!
//! Contrato que sigue (es lo que hace que Discord, OBS, Cámara… reciban vídeo):
//!
//! * Un único `IMFMediaStream` persistente, creado junto con el source. El
//!   `IMFPresentationDescriptor` se clona; no se crean streams nuevos en cada
//!   llamada.
//! * `Start` anuncia el stream (`MENewStream`/`MEUpdatedStream`), luego
//!   `MESourceStarted` y `MEStreamStarted`.
//! * Cada `RequestSample` guarda su token; un hilo "pacer" contesta con
//!   `MEMediaSample` a 30 fps con marcas de tiempo monótonas (reloj del sistema).
//!   Nunca se entrega un sample dentro de `RequestSample`, y los frames que no
//!   cambian reutilizan el mismo `IMFMediaBuffer` (cero copias).
//! * Todo lo que ocurre queda en `vcam-source.log` (ver `log.rs`).

use std::{
    collections::VecDeque,
    ffi::c_void,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, Once,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use camzu_vcam_ipc::{
    HEADER_BYTES, RingConfig, SOURCE_CLSID, frame_file_path, shm::MappedFile, viewers_counter,
};
use windows::{
    Win32::{
        Foundation::{
            CLASS_E_NOAGGREGATION, E_INVALIDARG, E_NOINTERFACE, E_UNEXPECTED, S_FALSE, S_OK,
        },
        Media::KernelStreaming::{
            IKsControl, IKsControl_Impl, KSCAMERAPROFILE_Legacy, KSIDENTIFIER,
            PINNAME_VIDEO_CAPTURE,
        },
        Media::MediaFoundation::{
            IMFActivate, IMFActivate_Impl, IMFAttributes, IMFAttributes_Impl, IMFGetService,
            IMFGetService_Impl, IMFMediaBuffer, IMFMediaEventGenerator,
            IMFMediaEventGenerator_Impl, IMFMediaEventQueue, IMFMediaSource, IMFMediaSource_Impl,
            IMFMediaSourceEx, IMFMediaSourceEx_Impl, IMFMediaStream, IMFMediaStream_Impl,
            IMFMediaStream2, IMFMediaStream2_Impl, IMFPresentationDescriptor, IMFStreamDescriptor,
            MEMediaSample, MENewStream, MESourceStarted, MESourceStopped, MEStreamStarted,
            MEStreamStopped, MEUpdatedStream, MF_ATTRIBUTE_TYPE, MF_ATTRIBUTES_MATCH_TYPE,
            MF_DEVICEMFT_SENSORPROFILE_COLLECTION, MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES,
            MF_DEVICESTREAM_FRAMESERVER_SHARED, MF_DEVICESTREAM_STREAM_CATEGORY,
            MF_DEVICESTREAM_STREAM_ID, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
            MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
            MF_E_INVALIDREQUEST, MF_E_INVALIDSTREAMNUMBER, MF_E_SHUTDOWN, MF_E_UNSUPPORTED_SERVICE,
            MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE,
            MF_MT_FRAME_RATE_RANGE_MAX, MF_MT_FRAME_RATE_RANGE_MIN, MF_MT_FRAME_SIZE,
            MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SAMPLE_SIZE,
            MF_MT_SUBTYPE, MF_STREAM_STATE, MF_STREAM_STATE_RUNNING, MF_VERSION,
            MF_VIRTUALCAMERA_PROVIDE_ASSOCIATED_CAMERA_SOURCES, MFCreateAttributes,
            MFCreateEventQueue, MFCreateMediaType, MFCreateMemoryBuffer,
            MFCreatePresentationDescriptor, MFCreateSample, MFCreateSensorProfile,
            MFCreateSensorProfileCollection, MFCreateStreamDescriptor, MFFrameSourceTypes_Color,
            MFGetSystemTime, MFMEDIASOURCE_IS_LIVE, MFMediaType_Video, MFSTARTUP_LITE,
            MFSampleExtension_CleanPoint, MFSampleExtension_Token, MFStartup,
            MFT_TRANSFORM_CLSID_Attribute, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
        },
        System::Com::StructuredStorage::PROPVARIANT,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, IClassFactory, IClassFactory_Impl},
    },
    core::{
        BOOL, GUID, HRESULT, HSTRING, IUnknown, IUnknownImpl, Interface, PCWSTR, PWSTR, Ref,
        implement,
    },
};

use crate::{
    frame::{FrameReader, fill_waiting},
    log::vlog,
};

/// Cadencia anunciada (30 fps) y su duración en unidades de 100 ns.
const FRAME_INTERVAL: Duration = Duration::from_nanos(33_333_333);
const FRAME_DURATION_100NS: i64 = 333_333;
/// Si el escritor lleva tanto sin publicar, se muestran barras de color.
const STALE_AFTER: Duration = Duration::from_secs(2);
/// `HRESULT_FROM_WIN32(ERROR_SET_NOT_FOUND)`: respuesta estándar de `IKsControl`
/// cuando no se soporta una propiedad.
const ERROR_SET_NOT_FOUND_HR: HRESULT = HRESULT(0x8007_0492_u32 as i32);

static MF_INIT: Once = Once::new();
static VIEWERS: AtomicU32 = AtomicU32::new(0);

/// Envoltorio para mover objetos de Media Foundation entre hilos.
///
/// Los tipos de `windows` son `!Send`/`!Sync` por defecto (puntero COM crudo),
/// pero los objetos MF que guardamos (colas de eventos, buffers, samples, el
/// propio source) son agile/free-threaded: MF los diseñó para usarse desde
/// cualquier hilo del MTA.
struct Free<T>(T);
// SAFETY: ver el comentario de `Free`; solo envolvemos objetos MF free-threaded.
unsafe impl<T> Send for Free<T> {}
// SAFETY: idem.
unsafe impl<T> Sync for Free<T> {}

fn init_mf() {
    MF_INIT.call_once(|| {
        // SAFETY: MFStartup es seguro desde cualquier hilo. No llamamos a
        // CoInitializeEx aquí: FrameServer ya inicializó COM en sus hilos.
        let result = unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) };
        vlog!("MFStartup -> {result:?}");
    });
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Publica el número de consumidores en la cabecera del anillo para que
/// `Camzu.exe` pueda dejar de transmitir cuando nadie esté viendo la cámara.
fn publish_viewers(count: u32) {
    let path = frame_file_path();
    let mapping = match MappedFile::open_full(&path) {
        Ok(mapping) => mapping,
        Err(err) => {
            vlog!(
                "viewers={count}: no se pudo abrir {}: {err}",
                path.display()
            );
            return;
        }
    };
    if mapping.len() < HEADER_BYTES {
        return;
    }
    // SAFETY: `mapping` mantiene viva la vista mientras se escribe el atómico.
    unsafe { viewers_counter(mapping.as_non_null()).store(count, Ordering::Release) };
    vlog!("viewers={count}");
}

fn add_viewer() {
    publish_viewers(VIEWERS.fetch_add(1, Ordering::AcqRel) + 1);
}

fn remove_viewer() {
    // Bucle CAS en lugar de `fetch_update`/`try_update`: el primero está
    // deprecado en las versiones nuevas de Rust y el segundo no existe en las
    // antiguas, y el canal es `stable`.
    let mut current = VIEWERS.load(Ordering::Acquire);
    while let Err(actual) = VIEWERS.compare_exchange_weak(
        current,
        current.saturating_sub(1),
        Ordering::AcqRel,
        Ordering::Acquire,
    ) {
        current = actual;
    }
    publish_viewers(VIEWERS.load(Ordering::Acquire));
}

/// Encola un evento sin valor (`VT_EMPTY`).
fn queue_event(queue: &IMFMediaEventQueue, event: i32) -> windows::core::Result<()> {
    let value = PROPVARIANT::default();
    // SAFETY: `value` es un PROPVARIANT VT_EMPTY válido y `queue` está vivo.
    unsafe { queue.QueueEventParamVar(event as u32, &GUID::zeroed(), S_OK, &value) }
}

/// Media type NV12 que se anuncia (resolución fija mientras viva el source).
fn media_type(
    config: RingConfig,
) -> windows::core::Result<windows::Win32::Media::MediaFoundation::IMFMediaType> {
    // SAFETY: los GUID son estáticos y `media_type` es válido.
    unsafe {
        let media_type = MFCreateMediaType()?;
        media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        media_type.SetUINT64(
            &MF_MT_FRAME_SIZE,
            (u64::from(config.width) << 32) | u64::from(config.height),
        )?;
        media_type.SetUINT64(&MF_MT_FRAME_RATE, (30u64 << 32) | 1)?;
        media_type.SetUINT64(&MF_MT_FRAME_RATE_RANGE_MIN, (30u64 << 32) | 1)?;
        media_type.SetUINT64(&MF_MT_FRAME_RATE_RANGE_MAX, (30u64 << 32) | 1)?;
        media_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
        media_type.SetUINT32(&MF_MT_DEFAULT_STRIDE, config.width)?;
        media_type.SetUINT32(&MF_MT_SAMPLE_SIZE, config.slot_bytes as u32)?;
        media_type.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        media_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        Ok(media_type)
    }
}

/// `MFCreateVirtualCamera::Start` activa el CLSID como `IMFActivate`, no como
/// `IMFMediaSource`. El activate guarda sus atributos y devuelve nuestro media
/// source en `ActivateObject`.
#[implement(IMFActivate, IMFAttributes)]
struct Activator {
    attributes: IMFAttributes,
    source: Mutex<Option<IMFMediaSource>>,
}

impl Activator {
    fn new() -> windows::core::Result<Self> {
        init_mf();
        let mut attributes = None;
        // SAFETY: `MFCreateAttributes` devuelve un almacén vacío válido.
        unsafe { MFCreateAttributes(&mut attributes, 2)? };
        let attributes = attributes.ok_or(windows::core::Error::from(E_INVALIDARG))?;
        // SAFETY: GUID estáticos y objeto válido.
        unsafe {
            attributes.SetUINT32(&MF_VIRTUALCAMERA_PROVIDE_ASSOCIATED_CAMERA_SOURCES, 0)?;
            attributes.SetGUID(
                &MFT_TRANSFORM_CLSID_Attribute,
                &GUID::from_u128(SOURCE_CLSID),
            )?;
        }
        let source: IMFMediaSource = MediaSource::new(attributes.clone())?.into();
        Ok(Self {
            attributes,
            source: Mutex::new(Some(source)),
        })
    }
}

impl IMFActivate_Impl for Activator_Impl {
    fn ActivateObject(
        &self,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        let source = lock(&self.source)
            .clone()
            .ok_or(windows::core::Error::from(E_INVALIDARG))?;
        // SAFETY: COM garantiza punteros válidos; `query` hace AddRef.
        let result = unsafe { Interface::query(&source, riid, ppv).ok() };
        vlog!("Activator::ActivateObject -> {result:?}");
        result
    }

    fn ShutdownObject(&self) -> windows::core::Result<()> {
        vlog!("Activator::ShutdownObject");
        if let Some(source) = lock(&self.source).clone() {
            // SAFETY: llamada COM normal sobre un source vivo.
            let _ = unsafe { source.Shutdown() };
        }
        Ok(())
    }

    fn DetachObject(&self) -> windows::core::Result<()> {
        vlog!("Activator::DetachObject");
        *lock(&self.source) = None;
        Ok(())
    }
}

macro_rules! impl_attributes {
    ($type:ident, $field:ident) => {
        impl IMFAttributes_Impl for $type {
            fn GetItem(
                &self,
                guidkey: *const GUID,
                pvalue: *mut PROPVARIANT,
            ) -> windows::core::Result<()> {
                // SAFETY: COM garantiza punteros válidos.
                unsafe { self.$field.GetItem(guidkey, Some(pvalue)) }
            }

            fn GetItemType(
                &self,
                guidkey: *const GUID,
            ) -> windows::core::Result<MF_ATTRIBUTE_TYPE> {
                // SAFETY: `guidkey` lo pasa COM.
                unsafe { self.$field.GetItemType(guidkey) }
            }

            fn CompareItem(
                &self,
                guidkey: *const GUID,
                value: *const PROPVARIANT,
            ) -> windows::core::Result<BOOL> {
                // SAFETY: COM garantiza punteros válidos.
                unsafe { self.$field.CompareItem(guidkey, value) }
            }

            fn Compare(
                &self,
                ptheirs: Ref<IMFAttributes>,
                matchtype: MF_ATTRIBUTES_MATCH_TYPE,
            ) -> windows::core::Result<BOOL> {
                // SAFETY: la cola de atributos es válida y el argumento puede ser nulo.
                unsafe { self.$field.Compare(ptheirs.ok().ok(), matchtype) }
            }

            fn GetUINT32(&self, guidkey: *const GUID) -> windows::core::Result<u32> {
                // SAFETY: COM garantiza un puntero válido.
                unsafe { self.$field.GetUINT32(guidkey) }
            }

            fn GetUINT64(&self, guidkey: *const GUID) -> windows::core::Result<u64> {
                // SAFETY: COM garantiza un puntero válido.
                unsafe { self.$field.GetUINT64(guidkey) }
            }

            fn GetDouble(&self, guidkey: *const GUID) -> windows::core::Result<f64> {
                unsafe { self.$field.GetDouble(guidkey) }
            }

            fn GetGUID(&self, guidkey: *const GUID) -> windows::core::Result<GUID> {
                // SAFETY: COM garantiza un puntero válido.
                unsafe { self.$field.GetGUID(guidkey) }
            }

            fn GetStringLength(&self, guidkey: *const GUID) -> windows::core::Result<u32> {
                unsafe { self.$field.GetStringLength(guidkey) }
            }

            fn GetString(
                &self,
                guidkey: *const GUID,
                pwszvalue: PWSTR,
                cchbufsize: u32,
                pcchlength: *mut u32,
            ) -> windows::core::Result<()> {
                if pwszvalue.is_null() {
                    return Err(windows::core::Error::from(E_INVALIDARG));
                }
                // SAFETY: COM garantiza `cchbufsize` caracteres escribibles en `pwszvalue`.
                let buffer =
                    unsafe { std::slice::from_raw_parts_mut(pwszvalue.0, cchbufsize as usize) };
                unsafe { self.$field.GetString(guidkey, buffer, Some(pcchlength)) }
            }

            fn GetAllocatedString(
                &self,
                guidkey: *const GUID,
                ppwszvalue: *mut PWSTR,
                pcchlength: *mut u32,
            ) -> windows::core::Result<()> {
                let result = unsafe {
                    self.$field
                        .GetAllocatedString(guidkey, ppwszvalue, pcchlength)
                };
                result
            }

            fn GetBlobSize(&self, guidkey: *const GUID) -> windows::core::Result<u32> {
                unsafe { self.$field.GetBlobSize(guidkey) }
            }

            fn GetBlob(
                &self,
                guidkey: *const GUID,
                pbuf: *mut u8,
                cbbufsize: u32,
                pcbblobsize: *mut u32,
            ) -> windows::core::Result<()> {
                if pbuf.is_null() {
                    return Err(windows::core::Error::from(E_INVALIDARG));
                }
                // SAFETY: COM garantiza `cbbufsize` bytes escribibles en `pbuf`.
                let buffer = unsafe { std::slice::from_raw_parts_mut(pbuf, cbbufsize as usize) };
                unsafe { self.$field.GetBlob(guidkey, buffer, Some(pcbblobsize)) }
            }

            fn GetAllocatedBlob(
                &self,
                guidkey: *const GUID,
                ppbuf: *mut *mut u8,
                pcbsize: *mut u32,
            ) -> windows::core::Result<()> {
                unsafe { self.$field.GetAllocatedBlob(guidkey, ppbuf, pcbsize) }
            }

            fn GetUnknown(
                &self,
                guidkey: *const GUID,
                riid: *const GUID,
                ppv: *mut *mut c_void,
            ) -> windows::core::Result<()> {
                // SAFETY: COM garantiza punteros válidos.
                // El wrapper de `windows` devuelve un tipo genérico; usamos la vtable
                // directamente para respetar la firma COM.
                let result = unsafe {
                    let vtbl = Interface::vtable(&self.$field);
                    (vtbl.GetUnknown)(Interface::as_raw(&self.$field), guidkey, riid, ppv).ok()
                };
                result
            }

            fn SetItem(
                &self,
                guidkey: *const GUID,
                value: *const PROPVARIANT,
            ) -> windows::core::Result<()> {
                unsafe { self.$field.SetItem(guidkey, value) }
            }

            fn DeleteItem(&self, guidkey: *const GUID) -> windows::core::Result<()> {
                unsafe { self.$field.DeleteItem(guidkey) }
            }

            fn DeleteAllItems(&self) -> windows::core::Result<()> {
                unsafe { self.$field.DeleteAllItems() }
            }

            fn SetUINT32(&self, guidkey: *const GUID, unvalue: u32) -> windows::core::Result<()> {
                unsafe { self.$field.SetUINT32(guidkey, unvalue) }
            }

            fn SetUINT64(&self, guidkey: *const GUID, unvalue: u64) -> windows::core::Result<()> {
                unsafe { self.$field.SetUINT64(guidkey, unvalue) }
            }

            fn SetDouble(&self, guidkey: *const GUID, fvalue: f64) -> windows::core::Result<()> {
                unsafe { self.$field.SetDouble(guidkey, fvalue) }
            }

            fn SetGUID(
                &self,
                guidkey: *const GUID,
                guidvalue: *const GUID,
            ) -> windows::core::Result<()> {
                unsafe { self.$field.SetGUID(guidkey, guidvalue) }
            }

            fn SetString(
                &self,
                guidkey: *const GUID,
                wszvalue: &PCWSTR,
            ) -> windows::core::Result<()> {
                unsafe { self.$field.SetString(guidkey, *wszvalue) }
            }

            fn SetBlob(
                &self,
                guidkey: *const GUID,
                pbuf: *const u8,
                cbbufsize: u32,
            ) -> windows::core::Result<()> {
                if pbuf.is_null() {
                    return Err(windows::core::Error::from(E_INVALIDARG));
                }
                // SAFETY: COM garantiza `cbbufsize` bytes legibles en `pbuf`.
                let buffer = unsafe { std::slice::from_raw_parts(pbuf, cbbufsize as usize) };
                unsafe { self.$field.SetBlob(guidkey, buffer) }
            }

            fn SetUnknown(
                &self,
                guidkey: *const GUID,
                punknown: Ref<windows::core::IUnknown>,
            ) -> windows::core::Result<()> {
                unsafe { self.$field.SetUnknown(guidkey, punknown.ok().ok()) }
            }

            fn LockStore(&self) -> windows::core::Result<()> {
                unsafe { self.$field.LockStore() }
            }

            fn UnlockStore(&self) -> windows::core::Result<()> {
                unsafe { self.$field.UnlockStore() }
            }

            fn GetCount(&self) -> windows::core::Result<u32> {
                let result = unsafe { self.$field.GetCount() };
                result
            }

            fn GetItemByIndex(
                &self,
                unindex: u32,
                pguidkey: *mut GUID,
                pvalue: *mut PROPVARIANT,
            ) -> windows::core::Result<()> {
                unsafe { self.$field.GetItemByIndex(unindex, pguidkey, Some(pvalue)) }
            }

            fn CopyAllItems(&self, pdest: Ref<IMFAttributes>) -> windows::core::Result<()> {
                let result = unsafe { self.$field.CopyAllItems(pdest.ok()?) };
                result
            }
        }
    };
}

impl_attributes!(Activator_Impl, attributes);
impl_attributes!(MediaSource_Impl, attributes);
impl_attributes!(MediaStream_Impl, attributes);

#[implement(IClassFactory)]
struct ClassFactory;

impl IClassFactory_Impl for ClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Ref<IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        if !punkouter.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        vlog!("ClassFactory::CreateInstance");
        let activator: IMFActivate = match Activator::new() {
            Ok(activator) => activator.into(),
            Err(err) => {
                vlog!("Activator::new falló: {err}");
                return Err(err);
            }
        };
        // SAFETY: COM garantiza que `riid` y `ppvobject` son punteros válidos.
        unsafe { Interface::query(&activator, riid, ppvobject).ok() }
    }

    fn LockServer(&self, _flock: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Estado compartido entre el stream (hilos de FrameServer) y el pacer.
struct StreamCore {
    queue: Free<IMFMediaEventQueue>,
    /// Referencia al source; se rellena en el primer `Start`/`CreatePresentationDescriptor`
    /// y se borra en `Shutdown` para romper el ciclo de referencias.
    source: Mutex<Option<Free<IMFMediaSource>>>,
    config: RingConfig,
    /// `Start` recibido y no `Stop`.
    running: AtomicBool,
    /// `IMFMediaStream2::SetStreamState` (por defecto RUNNING).
    stream_state: AtomicU32,
    shutdown: AtomicBool,
    tokens: Mutex<VecDeque<Option<Free<IUnknown>>>>,
    wake: Condvar,
}

impl StreamCore {
    fn stream_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
            && self.stream_state.load(Ordering::Acquire) == MF_STREAM_STATE_RUNNING.0 as u32
    }

    fn notify(&self) {
        self.wake.notify_all();
    }

    /// Hilo que contesta a los `RequestSample` a cadencia constante.
    fn pacer(self: Arc<Self>, mut reader: FrameReader) {
        // SAFETY: inicializa COM (MTA) en este hilo; MF lo necesita para crear
        // buffers y samples con seguridad.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        vlog!(
            "pacer en marcha ({}x{}, anillo enganchado={})",
            self.config.width,
            self.config.height,
            reader.is_attached()
        );
        let slot_bytes = self.config.slot_bytes;
        let mut cached: Option<Free<IMFMediaBuffer>> = None;
        let mut cached_is_live = false;
        let mut last_live = Instant::now();
        let mut next = Instant::now();
        let (mut total, mut fresh) = (0u64, 0u64);

        loop {
            // 1. Esperar a que haya un token y el stream esté en marcha.
            let token = {
                let mut tokens = lock(&self.tokens);
                loop {
                    if self.shutdown.load(Ordering::Acquire) {
                        vlog!("pacer termina (muestras={total}, frames nuevos={fresh})");
                        return;
                    }
                    if self.stream_running()
                        && let Some(token) = tokens.pop_front()
                    {
                        break token;
                    }
                    tokens = match self.wake.wait_timeout(tokens, Duration::from_millis(500)) {
                        Ok((guard, _)) => guard,
                        Err(poisoned) => poisoned.into_inner().0,
                    };
                }
            };

            // 2. Cadencia: un sample cada 33,3 ms con deadline absoluto.
            let now = Instant::now();
            if next > now {
                thread::sleep(next - now);
            } else if now - next > Duration::from_millis(100) {
                next = now; // llevábamos tiempo parados: no recuperar a ráfagas
            }
            next += FRAME_INTERVAL;
            if self.shutdown.load(Ordering::Acquire) || !self.stream_running() {
                continue; // el token se descarta; el consumidor pedirá otro
            }

            // 3. Elegir buffer: frame nuevo, el anterior o la pantalla de espera.
            reader.poll_attach();
            if reader.has_new() {
                // SAFETY: MFCreateMemoryBuffer devuelve un buffer de `slot_bytes`.
                if let Ok(buffer) = unsafe { MFCreateMemoryBuffer(slot_bytes as u32) }
                    && fill_buffer(&buffer, slot_bytes, |dst| reader.copy_new(dst))
                {
                    cached = Some(Free(buffer));
                    cached_is_live = true;
                    last_live = Instant::now();
                    fresh += 1;
                }
            }
            let stale = cached_is_live && last_live.elapsed() > STALE_AFTER;
            if cached.is_none() || stale {
                // SAFETY: idem.
                if let Ok(buffer) = unsafe { MFCreateMemoryBuffer(slot_bytes as u32) }
                    && fill_buffer(&buffer, slot_bytes, |dst| {
                        fill_waiting(dst, self.config.width, self.config.height);
                        true
                    })
                {
                    cached = Some(Free(buffer));
                    cached_is_live = false;
                    vlog!("mostrando la pantalla «Esperando tu teléfono» (sin frames del anillo)");
                }
            }
            let Some(buffer) = cached.as_ref() else {
                continue;
            };

            // 4. Construir y encolar el sample.
            match self.send_sample(&buffer.0, token) {
                Ok(()) => {
                    total += 1;
                    if total == 1 || total % 900 == 0 {
                        vlog!("samples entregados={total} (frames nuevos={fresh})");
                    }
                }
                Err(err) => vlog!("no se pudo entregar sample: {err}"),
            }
        }
    }

    fn send_sample(
        &self,
        buffer: &IMFMediaBuffer,
        token: Option<Free<IUnknown>>,
    ) -> windows::core::Result<()> {
        // SAFETY: todos los objetos MF son válidos y viven durante la llamada.
        unsafe {
            let sample = MFCreateSample()?;
            sample.AddBuffer(buffer)?;
            sample.SetSampleTime(MFGetSystemTime())?;
            sample.SetSampleDuration(FRAME_DURATION_100NS)?;
            sample.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
            sample.SetUnknown(
                &MFSampleExtension_Token,
                token.as_ref().map(|token| &token.0),
            )?;
            self.queue
                .0
                .QueueEventParamUnk(MEMediaSample.0 as u32, &GUID::zeroed(), S_OK, &sample)
        }
    }
}

/// Reserva `len` bytes dentro de `buffer`, deja que `fill` los escriba y fija
/// la longitud. Devuelve `false` si algo falla o `fill` lo indica.
fn fill_buffer(buffer: &IMFMediaBuffer, len: usize, fill: impl FnOnce(&mut [u8]) -> bool) -> bool {
    let mut data = std::ptr::null_mut();
    // SAFETY: `data` solo se usa mientras el buffer está bloqueado.
    if unsafe { buffer.Lock(&mut data, None, None) }.is_err() || data.is_null() {
        return false;
    }
    // SAFETY: el buffer se creó con `len` bytes y está bloqueado.
    let ok = fill(unsafe { std::slice::from_raw_parts_mut(data, len) });
    // SAFETY: el lock se adquirió justo arriba.
    let _ = unsafe { buffer.Unlock() };
    // SAFETY: `len` cabe en el buffer.
    ok && unsafe { buffer.SetCurrentLength(len as u32) }.is_ok()
}

struct SourceState {
    /// `MENewStream` ya enviado (la siguiente vez es `MEUpdatedStream`).
    announced: bool,
    /// Este source cuenta como consumidor en la cabecera del anillo.
    viewer: bool,
    shutdown: bool,
    /// Lector pendiente de entregarse al hilo pacer (se crea en el primer Start).
    reader: Option<FrameReader>,
    pacer_started: bool,
}

#[implement(
    IMFMediaSource,
    IMFMediaEventGenerator,
    IMFMediaSourceEx,
    IMFAttributes,
    IMFGetService,
    IKsControl
)]
struct MediaSource {
    queue: IMFMediaEventQueue,
    attributes: IMFAttributes,
    presentation: IMFPresentationDescriptor,
    stream: IMFMediaStream,
    stream_attributes: IMFAttributes,
    core: Arc<StreamCore>,
    state: Mutex<SourceState>,
}

impl MediaSource {
    fn new(activate_attributes: IMFAttributes) -> windows::core::Result<Self> {
        init_mf();
        let config = FrameReader::advertised_config();
        vlog!("MediaSource::new: {}x{}", config.width, config.height);

        let mut attrs = None;
        // SAFETY: MFCreateAttributes devuelve un almacén vacío válido.
        unsafe { MFCreateAttributes(&mut attrs, 8)? };
        let attributes = attrs.ok_or(windows::core::Error::from(E_INVALIDARG))?;
        // SAFETY: ambos objetos son válidos.
        unsafe { attributes.CopyAllItems(&activate_attributes)? };

        // Perfil legacy: obligatorio para apps que no entienden perfiles de cámara.
        // SAFETY: funciones MF con parámetros válidos.
        unsafe {
            let profiles = MFCreateSensorProfileCollection()?;
            let legacy = MFCreateSensorProfile(&KSCAMERAPROFILE_Legacy, 0, PCWSTR::null())?;
            let filter = HSTRING::from("((RES==;FRT<=30,1;SUT==))");
            legacy.AddProfileFilter(0, PCWSTR(filter.as_ptr()))?;
            profiles.AddProfile(&legacy)?;
            attributes.SetUnknown(&MF_DEVICEMFT_SENSORPROFILE_COLLECTION, &profiles)?;
            attributes.SetGUID(
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
            )?;
            attributes.SetString(
                &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
                &HSTRING::from("Camzu Camera"),
            )?;
        }

        // Stream único y persistente.
        let media_type = media_type(config)?;
        // SAFETY: `media_type` es válido; el descriptor copia la referencia.
        let descriptor = unsafe { MFCreateStreamDescriptor(0, &[Some(media_type.clone())]) }?;
        // SAFETY: el handler pertenece al descriptor.
        unsafe {
            descriptor
                .GetMediaTypeHandler()?
                .SetCurrentMediaType(&media_type)?
        };

        let mut stream_attrs = None;
        // SAFETY: MFCreateAttributes devuelve un almacén vacío válido.
        unsafe { MFCreateAttributes(&mut stream_attrs, 4)? };
        let stream_attributes = stream_attrs.ok_or(windows::core::Error::from(E_INVALIDARG))?;
        // SAFETY: GUID y valores estáticos. Los mismos atributos van en el
        // descriptor del stream y en el stream.
        unsafe {
            for target in [&stream_attributes, &descriptor.cast::<IMFAttributes>()?] {
                target.SetGUID(&MF_DEVICESTREAM_STREAM_CATEGORY, &PINNAME_VIDEO_CAPTURE)?;
                target.SetUINT32(&MF_DEVICESTREAM_STREAM_ID, 0)?;
                target.SetUINT32(&MF_DEVICESTREAM_FRAMESERVER_SHARED, 1)?;
                target.SetUINT32(
                    &MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES,
                    MFFrameSourceTypes_Color.0 as u32,
                )?;
            }
        }

        // SAFETY: descriptor válido.
        let presentation =
            unsafe { MFCreatePresentationDescriptor(Some(&[Some(descriptor.clone())])) }?;
        // SAFETY: el índice 0 existe.
        unsafe { presentation.SelectStream(0)? };

        // SAFETY: crea una cola de eventos vacía.
        let stream_queue = unsafe { MFCreateEventQueue() }?;
        let core = Arc::new(StreamCore {
            queue: Free(stream_queue),
            source: Mutex::new(None),
            config,
            running: AtomicBool::new(false),
            stream_state: AtomicU32::new(MF_STREAM_STATE_RUNNING.0 as u32),
            shutdown: AtomicBool::new(false),
            tokens: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
        });
        let stream: IMFMediaStream = MediaStream {
            core: Arc::clone(&core),
            descriptor,
            attributes: stream_attributes.clone(),
        }
        .into();

        // SAFETY: crea una cola de eventos vacía.
        let queue = unsafe { MFCreateEventQueue() }?;
        Ok(Self {
            queue,
            attributes,
            presentation,
            stream,
            stream_attributes,
            core,
            state: Mutex::new(SourceState {
                announced: false,
                viewer: false,
                shutdown: false,
                reader: Some(FrameReader::new(config)),
                pacer_started: false,
            }),
        })
    }
}

/// Guarda la referencia stream → source (necesaria para `GetMediaSource`).
fn ensure_back_reference(this: &MediaSource_Impl) {
    let mut slot = lock(&this.core.source);
    if slot.is_none() {
        *slot = Some(Free(this.to_interface::<IMFMediaSource>()));
    }
}

impl IMFMediaSource_Impl for MediaSource_Impl {
    fn GetCharacteristics(&self) -> windows::core::Result<u32> {
        Ok(MFMEDIASOURCE_IS_LIVE.0 as u32)
    }

    fn CreatePresentationDescriptor(&self) -> windows::core::Result<IMFPresentationDescriptor> {
        if lock(&self.state).shutdown {
            return Err(MF_E_SHUTDOWN.into());
        }
        ensure_back_reference(self);
        vlog!("CreatePresentationDescriptor");
        // SAFETY: el descriptor es válido; `Clone` crea una copia independiente
        // que referencia el mismo stream descriptor.
        unsafe { self.presentation.Clone() }
    }

    fn Start(
        &self,
        _ppresentationdescriptor: Ref<IMFPresentationDescriptor>,
        _pguidtimeformat: *const GUID,
        pvarstartposition: *const PROPVARIANT,
    ) -> windows::core::Result<()> {
        vlog!("Start");
        ensure_back_reference(self);
        let mut state = lock(&self.state);
        if state.shutdown {
            return Err(MF_E_SHUTDOWN.into());
        }

        // Pacer: se crea una sola vez y vive hasta `Shutdown`.
        if !state.pacer_started
            && let Some(reader) = state.reader.take()
        {
            let core = Arc::clone(&self.core);
            match thread::Builder::new()
                .name("camzu-pacer".into())
                .spawn(move || core.pacer(reader))
            {
                Ok(_) => state.pacer_started = true,
                Err(err) => {
                    vlog!("no se pudo crear el hilo pacer: {err}");
                    return Err(E_UNEXPECTED.into());
                }
            }
        }

        // 1. Anunciar el stream. 2. MESourceStarted. 3. MEStreamStarted.
        let stream_unknown: IUnknown = self.stream.cast()?;
        let event = if state.announced {
            MEUpdatedStream
        } else {
            MENewStream
        };
        // SAFETY: la cola AddRef el stream; FrameServer lo recibe aquí.
        unsafe {
            self.queue.QueueEventParamUnk(
                event.0 as u32,
                &GUID::zeroed(),
                S_OK,
                &stream_unknown,
            )?;
        }
        state.announced = true;

        let empty = PROPVARIANT::default();
        let position = if pvarstartposition.is_null() {
            &empty as *const PROPVARIANT
        } else {
            pvarstartposition
        };
        // SAFETY: `position` apunta a un PROPVARIANT válido durante la llamada.
        unsafe {
            self.queue.QueueEventParamVar(
                MESourceStarted.0 as u32,
                &GUID::zeroed(),
                S_OK,
                position,
            )?;
        }
        queue_event(&self.core.queue.0, MEStreamStarted.0)?;

        self.core.running.store(true, Ordering::Release);
        self.core.notify();
        if !state.viewer {
            state.viewer = true;
            add_viewer();
        }
        Ok(())
    }

    fn Stop(&self) -> windows::core::Result<()> {
        vlog!("Stop");
        let mut state = lock(&self.state);
        self.core.running.store(false, Ordering::Release);
        lock(&self.core.tokens).clear();
        if state.viewer {
            state.viewer = false;
            remove_viewer();
        }
        queue_event(&self.core.queue.0, MEStreamStopped.0)?;
        queue_event(&self.queue, MESourceStopped.0)
    }

    fn Pause(&self) -> windows::core::Result<()> {
        // Una fuente en vivo no se pausa (no anunciamos MFMEDIASOURCE_CAN_PAUSE).
        Err(MF_E_INVALIDREQUEST.into())
    }

    fn Shutdown(&self) -> windows::core::Result<()> {
        vlog!("Shutdown");
        {
            let mut state = lock(&self.state);
            if state.shutdown {
                return Ok(());
            }
            state.shutdown = true;
            if state.viewer {
                state.viewer = false;
                remove_viewer();
            }
            state.reader = None;
        }
        self.core.running.store(false, Ordering::Release);
        self.core.shutdown.store(true, Ordering::Release);
        lock(&self.core.tokens).clear();
        self.core.notify();
        // Rompe el ciclo source ↔ stream.
        *lock(&self.core.source) = None;
        // SAFETY: las colas pertenecen a este objeto.
        unsafe {
            let _ = self.core.queue.0.Shutdown();
            self.queue.Shutdown()
        }
    }
}

impl IMFGetService_Impl for MediaSource_Impl {
    fn GetService(
        &self,
        _guidservice: *const GUID,
        _riid: *const GUID,
        _ppvobject: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        Err(MF_E_UNSUPPORTED_SERVICE.into())
    }
}

impl IKsControl_Impl for MediaSource_Impl {
    fn KsProperty(
        &self,
        _property: *const KSIDENTIFIER,
        _propertylength: u32,
        _propertydata: *mut c_void,
        _datalength: u32,
        _bytesreturned: *mut u32,
    ) -> windows::core::Result<()> {
        Err(ERROR_SET_NOT_FOUND_HR.into())
    }

    fn KsMethod(
        &self,
        _method: *const KSIDENTIFIER,
        _methodlength: u32,
        _methoddata: *mut c_void,
        _datalength: u32,
        _bytesreturned: *mut u32,
    ) -> windows::core::Result<()> {
        Err(ERROR_SET_NOT_FOUND_HR.into())
    }

    fn KsEvent(
        &self,
        _event: *const KSIDENTIFIER,
        _eventlength: u32,
        _eventdata: *mut c_void,
        _datalength: u32,
        _bytesreturned: *mut u32,
    ) -> windows::core::Result<()> {
        Err(ERROR_SET_NOT_FOUND_HR.into())
    }
}

impl IMFMediaSourceEx_Impl for MediaSource_Impl {
    fn GetSourceAttributes(&self) -> windows::core::Result<IMFAttributes> {
        Ok(self.attributes.clone())
    }

    fn GetStreamAttributes(&self, dwstreamidentifier: u32) -> windows::core::Result<IMFAttributes> {
        if dwstreamidentifier != 0 {
            return Err(MF_E_INVALIDSTREAMNUMBER.into());
        }
        Ok(self.stream_attributes.clone())
    }

    fn SetD3DManager(&self, _pmanager: Ref<IUnknown>) -> windows::core::Result<()> {
        // No usamos D3D: entregamos NV12 en memoria de sistema.
        Ok(())
    }
}

macro_rules! impl_event_generator {
    ($type:ident, $this:ident => $queue:expr) => {
        impl IMFMediaEventGenerator_Impl for $type {
            fn GetEvent(
                &self,
                dwflags: windows::Win32::Media::MediaFoundation::MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS,
            ) -> windows::core::Result<windows::Win32::Media::MediaFoundation::IMFMediaEvent> {
                let $this = self;
                let queue: &IMFMediaEventQueue = $queue;
                // SAFETY: reenvío directo a la cola de eventos.
                unsafe { queue.GetEvent(dwflags.0) }
            }

            fn BeginGetEvent(
                &self,
                pcallback: Ref<windows::Win32::Media::MediaFoundation::IMFAsyncCallback>,
                punkstate: Ref<IUnknown>,
            ) -> windows::core::Result<()> {
                let $this = self;
                let queue: &IMFMediaEventQueue = $queue;
                // SAFETY: la cola es válida mientras viva el objeto.
                unsafe { queue.BeginGetEvent(pcallback.ok()?, punkstate.as_ref()) }
            }

            fn EndGetEvent(
                &self,
                presult: Ref<windows::Win32::Media::MediaFoundation::IMFAsyncResult>,
            ) -> windows::core::Result<windows::Win32::Media::MediaFoundation::IMFMediaEvent> {
                let $this = self;
                let queue: &IMFMediaEventQueue = $queue;
                // SAFETY: `presult` lo creó la cola.
                unsafe { queue.EndGetEvent(presult.ok()?) }
            }

            fn QueueEvent(
                &self,
                met: u32,
                guidextendedtype: *const GUID,
                hrstatus: HRESULT,
                pvvalue: *const PROPVARIANT,
            ) -> windows::core::Result<()> {
                let $this = self;
                let queue: &IMFMediaEventQueue = $queue;
                // SAFETY: los punteros los pasa el llamador COM y la cola los copia.
                unsafe { queue.QueueEventParamVar(met, guidextendedtype, hrstatus, pvvalue) }
            }
        }
    };
}

impl_event_generator!(MediaSource_Impl, this => &this.queue);
impl_event_generator!(MediaStream_Impl, this => &this.core.queue.0);

#[implement(IMFMediaStream2, IMFMediaStream, IMFMediaEventGenerator, IMFAttributes)]
struct MediaStream {
    core: Arc<StreamCore>,
    descriptor: IMFStreamDescriptor,
    attributes: IMFAttributes,
}

impl IMFMediaStream_Impl for MediaStream_Impl {
    fn GetMediaSource(&self) -> windows::core::Result<IMFMediaSource> {
        lock(&self.core.source)
            .as_ref()
            .map(|source| source.0.clone())
            .ok_or_else(|| MF_E_SHUTDOWN.into())
    }

    fn GetStreamDescriptor(&self) -> windows::core::Result<IMFStreamDescriptor> {
        Ok(self.descriptor.clone())
    }

    /// Solo guarda el token; el hilo pacer entrega el sample a su ritmo.
    fn RequestSample(&self, ptoken: Ref<IUnknown>) -> windows::core::Result<()> {
        if self.core.shutdown.load(Ordering::Acquire) {
            return Err(MF_E_SHUTDOWN.into());
        }
        let token = ptoken.as_ref().map(|token| Free(token.clone()));
        {
            let mut tokens = lock(&self.core.tokens);
            if tokens.len() >= 64 {
                tokens.pop_front();
            }
            tokens.push_back(token);
        }
        self.core.notify();
        Ok(())
    }
}

impl IMFMediaStream2_Impl for MediaStream_Impl {
    fn SetStreamState(&self, value: MF_STREAM_STATE) -> windows::core::Result<()> {
        vlog!("SetStreamState({})", value.0);
        self.core
            .stream_state
            .store(value.0 as u32, Ordering::Release);
        self.core.notify();
        Ok(())
    }

    fn GetStreamState(&self) -> windows::core::Result<MF_STREAM_STATE> {
        Ok(MF_STREAM_STATE(
            self.core.stream_state.load(Ordering::Acquire) as i32,
        ))
    }
}

/// Punto de entrada COM. El `sourceId` del dispositivo es este mismo CLSID.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if rclsid.is_null() || riid.is_null() || ppv.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: COM garantiza punteros válidos para los tres argumentos.
    if unsafe { *rclsid } != GUID::from_u128(SOURCE_CLSID) {
        vlog!("DllGetClassObject: CLSID desconocido");
        return E_NOINTERFACE;
    }
    vlog!("DllGetClassObject");
    let factory: IClassFactory = ClassFactory.into();
    // SAFETY: `riid` y `ppv` son válidos según el contrato COM.
    unsafe { Interface::query(&factory, riid, ppv) }
}

/// La DLL nunca se descarga: el pacer y los objetos MF pueden seguir vivos en
/// hilos de FrameServer, y descargarla bajo ellos sería un cuelgue seguro.
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
