//! Windows WASAPI 系统声与默认麦克风音频源。
//!
//! 本模块只进入 `recording-windows-audio` QA feature。COM 与全部 WASAPI 对象都在音频
//! worker 线程内创建和销毁；只有 `recording-windows-av-qa` 组合 feature 才会把它接入双轨会话。

use super::super::audio::{AudioTimestampPrecision, CapturedAudioChunk};
use super::super::audio_devices::{NativeRecordingAudioDevice, RecordingAudioDeviceKind};
use super::super::audio_worker::RecordingAudioSource;
use super::super::clock::RecordingSessionClock;
use super::windows_audio_contract::packet_after_activation;
use super::windows_audio_contract::{
    packet_timestamp_is_valid, packet_to_chunks, stop_endpoint, QpcClockMapper, StopTailMode,
    WasapiControlTimeline, WasapiStopEndpoint, WindowsAudioContractError, WindowsAudioEndpointFlow,
    WindowsAudioSourceKind, WASAPI_CHANNELS, WASAPI_TIMESTAMP_PRECISION,
};
use std::collections::VecDeque;
use std::ptr;
use std::time::Duration;
use thiserror::Error;
use windows::core::{Error as WindowsError, HSTRING, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, RPC_E_CHANGED_MODE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_NOPERSIST,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, WAVEFORMATEX,
};
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

const WASAPI_BUFFER_DURATION_100NS: i64 = 200_000;

#[derive(Debug, Error)]
pub enum WindowsWasapiAudioSourceError {
    #[error("WASAPI {operation} 失败（HRESULT {code:#010x}）")]
    WindowsApi { operation: &'static str, code: i32 },
    #[error("WASAPI 音频事件等待失败（HRESULT {0:#010x}）")]
    WaitFailed(i32),
    #[error("WASAPI 返回了无效的音频 packet 指针")]
    InvalidPacketPointer,
    #[error("WASAPI packet 时间戳无效")]
    InvalidPacketTimestamp,
    #[error("WASAPI packet 与上一 packet 的时间区间重叠")]
    PacketTimelineOverlap,
    #[error("WASAPI 音频流已经停止")]
    StreamStopped,
    #[error(transparent)]
    Contract(#[from] WindowsAudioContractError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsWasapiAudioSourcePlan {
    kind: WindowsAudioSourceKind,
    device_id: Option<String>,
}

impl WindowsWasapiAudioSourcePlan {
    pub fn system_loopback(device_id: Option<String>) -> Self {
        Self {
            kind: WindowsAudioSourceKind::SystemLoopback,
            device_id,
        }
    }

    pub fn microphone(device_id: Option<String>) -> Self {
        Self {
            kind: WindowsAudioSourceKind::DefaultMicrophone,
            device_id,
        }
    }

    pub const fn channels(&self) -> u16 {
        WASAPI_CHANNELS
    }

    pub fn connect(
        self,
        clock: RecordingSessionClock,
    ) -> Result<WindowsWasapiAudioSource, WindowsWasapiAudioSourceError> {
        WindowsWasapiAudioSource::connect(self.kind, self.device_id, clock)
    }
}

pub fn enumerate_recording_audio_devices(
) -> Result<Vec<NativeRecordingAudioDevice>, WindowsWasapiAudioSourceError> {
    let _com = ComApartment::initialize()?;
    let enumerator: IMMDeviceEnumerator = unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(|error| windows_api_error("创建 endpoint enumerator", error))?
    };
    let default_render = default_endpoint_id(&enumerator, eRender);
    let default_capture = default_endpoint_id(&enumerator, eCapture);
    let mut devices = Vec::new();
    enumerate_endpoint_flow(
        &enumerator,
        eRender,
        RecordingAudioDeviceKind::SystemAudio,
        default_render.as_deref(),
        &mut devices,
    )?;
    enumerate_endpoint_flow(
        &enumerator,
        eCapture,
        RecordingAudioDeviceKind::Microphone,
        default_capture.as_deref(),
        &mut devices,
    )?;
    Ok(devices)
}

fn default_endpoint_id(
    enumerator: &IMMDeviceEnumerator,
    flow: windows::Win32::Media::Audio::EDataFlow,
) -> Option<String> {
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(flow, eConsole) }.ok()?;
    endpoint_id(&device).ok()
}

fn enumerate_endpoint_flow(
    enumerator: &IMMDeviceEnumerator,
    flow: windows::Win32::Media::Audio::EDataFlow,
    kind: RecordingAudioDeviceKind,
    default_id: Option<&str>,
    output: &mut Vec<NativeRecordingAudioDevice>,
) -> Result<(), WindowsWasapiAudioSourceError> {
    let collection = unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }
        .map_err(|error| windows_api_error("枚举活动 endpoint", error))?;
    let count = unsafe { collection.GetCount() }
        .map_err(|error| windows_api_error("读取 endpoint 数量", error))?;
    for index in 0..count {
        let device = unsafe { collection.Item(index) }
            .map_err(|error| windows_api_error("读取 endpoint", error))?;
        let native_id = endpoint_id(&device)?;
        let label = endpoint_label(&device).unwrap_or_else(|_| match kind {
            RecordingAudioDeviceKind::SystemAudio => "Audio output".to_string(),
            RecordingAudioDeviceKind::Microphone => "Microphone".to_string(),
        });
        output.push(NativeRecordingAudioDevice {
            kind,
            is_default: default_id == Some(native_id.as_str()),
            native_id,
            label,
        });
    }
    Ok(())
}

fn endpoint_id(
    device: &windows::Win32::Media::Audio::IMMDevice,
) -> Result<String, WindowsWasapiAudioSourceError> {
    let value =
        unsafe { device.GetId() }.map_err(|error| windows_api_error("读取 endpoint ID", error))?;
    let result = unsafe { value.to_string() }
        .map_err(|error| windows_api_error("转换 endpoint ID", error.into()));
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    result
}

fn endpoint_label(
    device: &windows::Win32::Media::Audio::IMMDevice,
) -> Result<String, WindowsWasapiAudioSourceError> {
    let store = unsafe { device.OpenPropertyStore(STGM_READ) }
        .map_err(|error| windows_api_error("打开 endpoint 属性", error))?;
    let mut value = unsafe { store.GetValue(&PKEY_Device_FriendlyName) }
        .map_err(|error| windows_api_error("读取 endpoint 名称", error))?;
    let text = match unsafe { PropVariantToStringAlloc(&value) } {
        Ok(text) => text,
        Err(error) => {
            unsafe {
                let _ = PropVariantClear(&mut value);
            }
            return Err(windows_api_error("转换 endpoint 名称", error));
        }
    };
    let result = unsafe { text.to_string() }
        .map_err(|error| windows_api_error("解码 endpoint 名称", error.into()));
    unsafe {
        CoTaskMemFree(Some(text.0.cast()));
        let _ = PropVariantClear(&mut value);
    }
    result
}

pub struct WindowsWasapiAudioSource {
    capture_client: IAudioCaptureClient,
    audio_client: IAudioClient,
    event: OwnedEvent,
    clock: RecordingSessionClock,
    mapper: QpcClockMapper,
    pending: VecDeque<CapturedAudioChunk>,
    buffer_frames: u32,
    next_sequence: u64,
    last_packet_end_ns: Option<u64>,
    control_timeline: WasapiControlTimeline,
    not_before_ns: u64,
    running: bool,
    // 必须最后销毁：前面的 COM interface 字段先 Drop，再执行 CoUninitialize。
    _com: ComApartment,
}

impl WindowsWasapiAudioSource {
    fn connect(
        kind: WindowsAudioSourceKind,
        device_id: Option<String>,
        clock: RecordingSessionClock,
    ) -> Result<Self, WindowsWasapiAudioSourceError> {
        let com = ComApartment::initialize()?;
        let enumerator: IMMDeviceEnumerator = unsafe {
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|error| windows_api_error("创建 endpoint enumerator", error))?
        };
        let data_flow = match kind.endpoint_flow() {
            WindowsAudioEndpointFlow::Render => eRender,
            WindowsAudioEndpointFlow::Capture => eCapture,
        };
        let device = match device_id {
            Some(device_id) => unsafe {
                enumerator
                    .GetDevice(&HSTRING::from(device_id))
                    .map_err(|error| windows_api_error("取得指定 endpoint", error))?
            },
            None => unsafe {
                enumerator
                    .GetDefaultAudioEndpoint(data_flow, eConsole)
                    .map_err(|error| windows_api_error("取得默认 endpoint", error))?
            },
        };
        let audio_client: IAudioClient = unsafe {
            device
                .Activate(CLSCTX_ALL, None)
                .map_err(|error| windows_api_error("激活 IAudioClient", error))?
        };
        let format = normalized_wave_format();
        let stream_flags = stream_flags(kind);
        unsafe {
            audio_client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    stream_flags,
                    WASAPI_BUFFER_DURATION_100NS,
                    0,
                    &format,
                    None,
                )
                .map_err(|error| windows_api_error("初始化 shared stream", error))?;
        }
        // 请求时长不等于实际容量；正常停止时用实际帧数限制剩余 packet 排空。
        let buffer_frames = unsafe { audio_client.GetBufferSize() }
            .map_err(|error| windows_api_error("读取 endpoint 帧容量", error))?;
        let event = OwnedEvent::create()?;
        unsafe {
            audio_client
                .SetEventHandle(event.raw())
                .map_err(|error| windows_api_error("绑定 capture event", error))?;
        }
        let capture_client: IAudioCaptureClient = unsafe {
            audio_client
                .GetService()
                .map_err(|error| windows_api_error("取得 IAudioCaptureClient", error))?
        };
        let mapper = calibrate_qpc(&clock)?;

        Ok(Self {
            capture_client,
            audio_client,
            event,
            clock,
            mapper,
            pending: VecDeque::new(),
            buffer_frames,
            next_sequence: 0,
            last_packet_end_ns: None,
            control_timeline: WasapiControlTimeline::default(),
            not_before_ns: 0,
            // 音频 worker 取得首视频帧释放信号后再激活，不在准备阶段积累原生 packet。
            running: false,
            _com: com,
        })
    }

    fn read_packet(&mut self) -> Result<(), WindowsWasapiAudioSourceError> {
        let mut data = ptr::null_mut();
        let mut frame_count = 0_u32;
        let mut flags = 0_u32;
        let mut qpc_position_100ns = 0_u64;
        unsafe {
            self.capture_client
                .GetBuffer(
                    &mut data,
                    &mut frame_count,
                    &mut flags,
                    None,
                    Some(&mut qpc_position_100ns),
                )
                .map_err(|error| windows_api_error("读取 capture packet", error))?;
        }

        let packet_result = self.copy_packet(data, frame_count, flags, qpc_position_100ns);
        let release_result = unsafe {
            self.capture_client
                .ReleaseBuffer(frame_count)
                .map_err(|error| windows_api_error("释放 capture packet", error))
        };
        match (packet_result, release_result) {
            (Err(error), _) => Err(error),
            (Ok(()), Err(error)) => Err(error),
            (Ok(()), Ok(())) => Ok(()),
        }
    }

    fn copy_packet(
        &mut self,
        data: *mut u8,
        frame_count: u32,
        flags: u32,
        qpc_position_100ns: u64,
    ) -> Result<(), WindowsWasapiAudioSourceError> {
        if flags & (AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32) != 0 {
            return Err(WindowsWasapiAudioSourceError::InvalidPacketTimestamp);
        }
        let captured_at_ns = self.mapper.map_100ns(qpc_position_100ns)?;
        let silent = flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
        let sample_count = usize::try_from(frame_count)
            .ok()
            .and_then(|frames| frames.checked_mul(usize::from(WASAPI_CHANNELS)))
            .ok_or(WindowsAudioContractError::SampleLengthOverflow)?;
        let mut aligned_buffer: Option<Vec<f32>> = None;
        let samples = if silent || frame_count == 0 {
            None
        } else {
            if data.is_null() {
                return Err(WindowsWasapiAudioSourceError::InvalidPacketPointer);
            }
            let float_ptr = data.cast::<f32>();
            if float_ptr.is_aligned() {
                Some(unsafe { std::slice::from_raw_parts(float_ptr, sample_count) })
            } else {
                let mut buffer = vec![0.0_f32; sample_count];
                let byte_count = sample_count
                    .checked_mul(std::mem::size_of::<f32>())
                    .ok_or(WindowsAudioContractError::SampleLengthOverflow)?;
                unsafe {
                    ptr::copy_nonoverlapping(data, buffer.as_mut_ptr().cast::<u8>(), byte_count);
                }
                Some(aligned_buffer.insert(buffer).as_slice())
            }
        };
        let packet = packet_to_chunks(self.next_sequence, captured_at_ns, frame_count, samples)?;
        drop(aligned_buffer);
        if !packet_timestamp_is_valid(captured_at_ns, self.last_packet_end_ns) {
            return Err(WindowsWasapiAudioSourceError::PacketTimelineOverlap);
        }
        let packet = packet_after_activation(packet, self.not_before_ns)?;
        self.next_sequence = packet.next_sequence;
        self.last_packet_end_ns = Some(packet.end_ns);
        self.pending.extend(packet.chunks);
        Ok(())
    }

    fn next_packet_size(&self) -> Result<u32, WindowsWasapiAudioSourceError> {
        unsafe {
            self.capture_client
                .GetNextPacketSize()
                .map_err(|error| windows_api_error("查询 capture packet", error))
        }
    }

    fn next_packet_available(&self) -> Result<bool, WindowsWasapiAudioSourceError> {
        Ok(self.next_packet_size()? > 0)
    }

    fn stop_and_reset(&mut self) -> Result<(), WindowsWasapiAudioSourceError> {
        let buffer_frames = self.buffer_frames;
        stop_endpoint(self, StopTailMode::Discard, buffer_frames)
    }

    fn next_control_timestamp(&mut self) -> Result<u64, WindowsWasapiAudioSourceError> {
        Ok(self
            .control_timeline
            .next_timestamp(self.clock.now_ns(), self.last_packet_end_ns)?)
    }

    fn start_stream(&mut self) -> Result<bool, WindowsWasapiAudioSourceError> {
        if self.running {
            return Ok(false);
        }
        unsafe {
            self.audio_client
                .Start()
                .map_err(|error| windows_api_error("启动 capture stream", error))?;
        }
        self.running = true;
        Ok(true)
    }
}

impl WasapiStopEndpoint for WindowsWasapiAudioSource {
    type Error = WindowsWasapiAudioSourceError;

    fn stop_stream(&mut self) -> Result<(), Self::Error> {
        if self.running {
            unsafe {
                self.audio_client
                    .Stop()
                    .map_err(|error| windows_api_error("停止 capture stream", error))?;
            }
            self.running = false;
        }
        Ok(())
    }

    fn next_packet_frames(&mut self) -> Result<u32, Self::Error> {
        self.next_packet_size()
    }

    fn read_packet(&mut self) -> Result<(), Self::Error> {
        WindowsWasapiAudioSource::read_packet(self)
    }

    fn reset_stream(&mut self) -> Result<(), Self::Error> {
        unsafe {
            self.audio_client
                .Reset()
                .map_err(|error| windows_api_error("重置 capture stream", error))
        }
    }

    fn discard_pending(&mut self) {
        self.pending.clear();
    }
}

impl RecordingAudioSource for WindowsWasapiAudioSource {
    type Error = WindowsWasapiAudioSourceError;

    fn timestamp_precision(&self) -> AudioTimestampPrecision {
        WASAPI_TIMESTAMP_PRECISION
    }

    fn start_capture(&mut self) -> Result<Option<u64>, Self::Error> {
        if self.start_stream()? {
            self.not_before_ns = self.next_control_timestamp()?;
        }
        Ok(Some(self.not_before_ns))
    }

    fn capture_next_available(
        &mut self,
        timeout: Duration,
    ) -> Result<Option<CapturedAudioChunk>, Self::Error> {
        if !self.running {
            return Err(WindowsWasapiAudioSourceError::StreamStopped);
        }
        if let Some(chunk) = self.pending.pop_front() {
            return Ok(Some(chunk));
        }
        if !self.next_packet_available()? {
            match unsafe { WaitForSingleObject(self.event.raw(), duration_to_wait_ms(timeout)) } {
                WAIT_OBJECT_0 => {}
                WAIT_TIMEOUT => return Ok(None),
                WAIT_FAILED => {
                    return Err(WindowsWasapiAudioSourceError::WaitFailed(
                        WindowsError::from_thread().code().0,
                    ));
                }
                result => {
                    return Err(WindowsWasapiAudioSourceError::WaitFailed(result.0 as i32));
                }
            }
        }
        if !self.next_packet_available()? {
            return Ok(None);
        }
        self.read_packet()?;
        Ok(self.pending.pop_front())
    }

    fn control_timestamp_ns(&mut self) -> Result<u64, Self::Error> {
        self.next_control_timestamp()
    }

    fn pause_capture(&mut self) -> Result<u64, Self::Error> {
        self.stop_and_reset()?;
        self.next_control_timestamp()
    }

    fn resume_capture(&mut self) -> Result<u64, Self::Error> {
        self.start_stream()?;
        let resumed_at_ns = self.next_control_timestamp()?;
        self.not_before_ns = resumed_at_ns;
        Ok(resumed_at_ns)
    }

    fn stop_capture(&mut self) -> Result<u64, Self::Error> {
        let buffer_frames = self.buffer_frames;
        stop_endpoint(self, StopTailMode::Preserve, buffer_frames)?;
        self.next_control_timestamp()
    }

    fn take_stopped_chunks(&mut self) -> Result<Vec<CapturedAudioChunk>, Self::Error> {
        Ok(self.pending.drain(..).collect())
    }
}

impl Drop for WindowsWasapiAudioSource {
    fn drop(&mut self) {
        let _ = self.stop_and_reset();
    }
}

struct ComApartment {
    needs_uninit: bool,
}

impl ComApartment {
    fn initialize() -> Result<Self, WindowsWasapiAudioSourceError> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self { needs_uninit: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                needs_uninit: false,
            })
        } else {
            Err(windows_api_error(
                "初始化 COM apartment",
                WindowsError::from_hresult(hr),
            ))
        }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.needs_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

struct OwnedEvent(HANDLE);

impl OwnedEvent {
    fn create() -> Result<Self, WindowsWasapiAudioSourceError> {
        let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .map_err(|error| windows_api_error("创建 capture event", error))?;
        Ok(Self(event))
    }

    const fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedEvent {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn normalized_wave_format() -> WAVEFORMATEX {
    let block_align = WASAPI_CHANNELS * 4;
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
        nChannels: WASAPI_CHANNELS,
        nSamplesPerSec: super::super::audio::AUDIO_SAMPLE_RATE_HZ,
        nAvgBytesPerSec: super::super::audio::AUDIO_SAMPLE_RATE_HZ * u32::from(block_align),
        nBlockAlign: block_align,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

fn stream_flags(kind: WindowsAudioSourceKind) -> u32 {
    let common = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
        | AUDCLNT_STREAMFLAGS_NOPERSIST;
    if kind.uses_loopback() {
        common | AUDCLNT_STREAMFLAGS_LOOPBACK
    } else {
        common
    }
}

fn calibrate_qpc(
    clock: &RecordingSessionClock,
) -> Result<QpcClockMapper, WindowsWasapiAudioSourceError> {
    let mut frequency = 0_i64;
    let mut counter = 0_i64;
    unsafe {
        QueryPerformanceFrequency(&mut frequency)
            .map_err(|error| windows_api_error("读取 QPC frequency", error))?;
    }
    let before_ns = clock.now_ns();
    unsafe {
        QueryPerformanceCounter(&mut counter)
            .map_err(|error| windows_api_error("读取 QPC counter", error))?;
    }
    let after_ns = clock.now_ns();
    Ok(QpcClockMapper::from_calibration(
        counter, frequency, before_ns, after_ns,
    )?)
}

fn duration_to_wait_ms(timeout: Duration) -> u32 {
    if timeout.is_zero() {
        return 0;
    }
    timeout.as_millis().clamp(1, u128::from(u32::MAX)) as u32
}

fn windows_api_error(
    operation: &'static str,
    error: WindowsError,
) -> WindowsWasapiAudioSourceError {
    WindowsWasapiAudioSourceError::WindowsApi {
        operation,
        code: error.code().0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_endpoint_is_retained_by_the_source_plan() {
        assert_eq!(
            WindowsWasapiAudioSourcePlan::system_loopback(Some("render-endpoint".to_string()))
                .device_id
                .as_deref(),
            Some("render-endpoint")
        );
        assert_eq!(
            WindowsWasapiAudioSourcePlan::microphone(Some("capture-endpoint".to_string()))
                .device_id
                .as_deref(),
            Some("capture-endpoint")
        );
    }

    #[test]
    fn requested_format_is_normalized_stereo_float() {
        let format = normalized_wave_format();
        let format_tag = format.wFormatTag;
        let channels = format.nChannels;
        let sample_rate = format.nSamplesPerSec;
        let block_align = format.nBlockAlign;
        let average_bytes = format.nAvgBytesPerSec;
        let bits_per_sample = format.wBitsPerSample;
        assert_eq!(format_tag, WAVE_FORMAT_IEEE_FLOAT as u16);
        assert_eq!(channels, 2);
        assert_eq!(sample_rate, 48_000);
        assert_eq!(block_align, 8);
        assert_eq!(average_bytes, 384_000);
        assert_eq!(bits_per_sample, 32);
    }

    #[test]
    fn loopback_flag_is_only_added_for_system_sound() {
        let system = stream_flags(WindowsAudioSourceKind::SystemLoopback);
        let microphone = stream_flags(WindowsAudioSourceKind::DefaultMicrophone);

        assert_ne!(system & AUDCLNT_STREAMFLAGS_LOOPBACK, 0);
        assert_eq!(microphone & AUDCLNT_STREAMFLAGS_LOOPBACK, 0);
        assert_ne!(microphone & AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 0);
        assert_ne!(microphone & AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, 0);
    }

    #[test]
    fn wait_timeout_rounds_up_sub_millisecond_values() {
        assert_eq!(duration_to_wait_ms(Duration::ZERO), 0);
        assert_eq!(duration_to_wait_ms(Duration::from_nanos(1)), 1);
        assert_eq!(duration_to_wait_ms(Duration::from_millis(50)), 50);
    }
}
