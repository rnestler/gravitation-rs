extern crate bytemuck;
extern crate gravitation;
extern crate pollster;
extern crate rand;
extern crate wgpu;
extern crate winit;

use std::sync::{
    mpsc::{channel, Sender},
    Arc, Mutex,
};
use std::thread;

use winit::application::ApplicationHandler;
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use rand::Rng;
use wgpu::util::DeviceExt;

use gravitation::*;

const SCREEN_WIDTH: u32 = 1920;
const SCREEN_HEIGHT: u32 = 1080;
const SCREEN_DEEPNESS: u32 = 1000;
const STAR_COUNT: usize = 300;

const REVERSE_GRAVITY: f64 = 50.0;
const STAR_SIZE: f64 = 20.0;

enum ThreadCommand {
    Reset,
    Pause,
}

fn make_world() -> World {
    let mut rng = rand::thread_rng();
    let prng_init: (u32, u32, u32, u32) = rng.gen();
    let mut world = World::new(
        SCREEN_WIDTH,
        SCREEN_HEIGHT,
        SCREEN_DEEPNESS,
        REVERSE_GRAVITY,
        STAR_SIZE,
    );
    world.add_random_stars(STAR_COUNT, Some(prng_init));
    world
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    pos: [f32; 2],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct StarInstance {
    center: [f32; 2],
    size_alpha: [f32; 2],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ScreenUniform {
    screen_size: [f32; 2],
    _padding: [f32; 2],
}

const QUAD_VERTICES: &[Vertex] = &[
    Vertex { pos: [-1.0, -1.0] },
    Vertex { pos: [1.0, -1.0] },
    Vertex { pos: [-1.0, 1.0] },
    Vertex { pos: [-1.0, 1.0] },
    Vertex { pos: [1.0, -1.0] },
    Vertex { pos: [1.0, 1.0] },
];

const SHADER_SRC: &str = r#"
struct ScreenUniform {
    screen_size: vec2<f32>,
};

@group(0) @binding(0)
var<uniform> screen: ScreenUniform;

struct VertexInput {
    @location(0) pos: vec2<f32>,
};

struct InstanceInput {
    @location(1) center: vec2<f32>,
    @location(2) size_alpha: vec2<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
};

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    var out: VertexOutput;
    let size = instance.size_alpha.x;
    let pixel_pos = instance.center + vertex.pos * size;
    let ndc_x = (pixel_pos.x / screen.screen_size.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (pixel_pos.y / screen.screen_size.y) * 2.0;
    out.clip_position = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.uv = vertex.pos;
    out.alpha = instance.size_alpha.y;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let dist = length(in.uv);
    if (dist > 1.0) {
        discard;
    }
    let a = in.alpha * (1.0 - dist * dist);
    return vec4<f32>(1.0, 1.0, 1.0, a);
}
"#;

struct WgpuState {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    render_pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    instance_buffer: wgpu::Buffer,
    screen_uniform_buffer: wgpu::Buffer,
    screen_bind_group: wgpu::BindGroup,
}

impl WgpuState {
    fn new(window: Arc<Window>) -> Self {
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window.clone()).unwrap();

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .unwrap();

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("Device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        ))
        .unwrap();

        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width, size.height)
            .unwrap();
        config.present_mode = wgpu::PresentMode::AutoVsync;
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(SHADER_SRC)),
        });

        let screen_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Screen Uniform"),
            contents: bytemuck::cast_slice(&[ScreenUniform {
                screen_size: [size.width as f32, size.height as f32],
                _padding: [0.0, 0.0],
            }]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let screen_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Screen BGL"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        let screen_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Screen BG"),
            layout: &screen_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: screen_uniform_buffer.as_entire_binding(),
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Pipeline Layout"),
            bind_group_layouts: &[&screen_bind_group_layout],
            push_constant_ranges: &[],
        });

        let render_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Render Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[
                    wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &[wgpu::VertexAttribute {
                            offset: 0,
                            shader_location: 0,
                            format: wgpu::VertexFormat::Float32x2,
                        }],
                    },
                    wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<StarInstance>() as wgpu::BufferAddress,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &[
                            wgpu::VertexAttribute {
                                offset: 0,
                                shader_location: 1,
                                format: wgpu::VertexFormat::Float32x2,
                            },
                            wgpu::VertexAttribute {
                                offset: std::mem::size_of::<[f32; 2]>() as wgpu::BufferAddress,
                                shader_location: 2,
                                format: wgpu::VertexFormat::Float32x2,
                            },
                        ],
                    },
                ],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Vertex Buffer"),
            contents: bytemuck::cast_slice(QUAD_VERTICES),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Instance Buffer"),
            size: (STAR_COUNT * std::mem::size_of::<StarInstance>()) as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            surface,
            device,
            queue,
            config,
            render_pipeline,
            vertex_buffer,
            instance_buffer,
            screen_uniform_buffer,
            screen_bind_group,
        }
    }

    fn resize(&mut self, new_size: winit::dpi::PhysicalSize<u32>) {
        if new_size.width == 0 || new_size.height == 0 {
            return;
        }
        self.config.width = new_size.width;
        self.config.height = new_size.height;
        self.surface.configure(&self.device, &self.config);
        self.queue.write_buffer(
            &self.screen_uniform_buffer,
            0,
            bytemuck::cast_slice(&[ScreenUniform {
                screen_size: [new_size.width as f32, new_size.height as f32],
                _padding: [0.0, 0.0],
            }]),
        );
    }

    fn render(&mut self, instances: &[StarInstance]) {
        self.queue
            .write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(instances));

        let frame = match self.surface.get_current_texture() {
            Ok(f) => f,
            Err(_) => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Render Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            render_pass.set_pipeline(&self.render_pipeline);
            render_pass.set_bind_group(0, &self.screen_bind_group, &[]);
            render_pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
            render_pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
            render_pass.draw(0..6, 0..instances.len() as u32);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        frame.present();
    }
}

struct App {
    window: Option<Arc<Window>>,
    wgpu: Option<WgpuState>,
    world: Arc<Mutex<World>>,
    tx: Sender<ThreadCommand>,
    camera_pos: Dimension,
    camera_speed: Dimension,
    last_mouse_pos: PhysicalPosition<f64>,
    left_mouse_down: bool,
    pending_drag_start: bool,
}

impl App {
    fn new() -> Self {
        let world = Arc::new(Mutex::new(make_world()));
        let update_world = world.clone();
        let (tx, rx) = channel();

        thread::spawn(move || {
            let mut running = true;
            let mut total_time = std::time::Duration::new(0, 0);
            let mut frame_count = 0u64;
            const PRINT_INTERVAL: u64 = 60;
            loop {
                let mut world_copy = match rx.try_recv() {
                    Ok(ThreadCommand::Reset) => make_world(),
                    Ok(ThreadCommand::Pause) => {
                        running = !running;
                        update_world.lock().unwrap().clone()
                    }
                    _ => update_world.lock().unwrap().clone(),
                };
                if running {
                    let start = std::time::Instant::now();
                    world_copy.update();
                    let elapsed = start.elapsed();
                    total_time += elapsed;
                    frame_count += 1;

                    if frame_count % PRINT_INTERVAL == 0 {
                        let avg_ms = (total_time.as_secs() as f64 * 1000.0
                            + total_time.subsec_nanos() as f64 / 1_000_000.0)
                            / frame_count as f64;
                        println!("[physics] avg update time: {:.4}ms ({} samples)", avg_ms, frame_count);
                    }

                    *update_world.lock().unwrap() = world_copy;
                } else {
                    thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        });

        Self {
            window: None,
            wgpu: None,
            world,
            tx,
            camera_pos: Dimension::new(),
            camera_speed: Dimension::new(),
            last_mouse_pos: PhysicalPosition::new(0.0, 0.0),
            left_mouse_down: false,
            pending_drag_start: false,
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window = Arc::new(
            event_loop
                .create_window(
                    Window::default_attributes()
                        .with_title("Gravity simulation")
                        .with_inner_size(winit::dpi::LogicalSize::new(SCREEN_WIDTH, SCREEN_HEIGHT)),
                )
                .unwrap(),
        );
        let wgpu_state = WgpuState::new(window.clone());
        self.window = Some(window);
        self.wgpu = Some(wgpu_state);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }

            WindowEvent::KeyboardInput { event, .. } => match event.state {
                ElementState::Pressed => match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape) => {
                        event_loop.exit();
                    }
                    PhysicalKey::Code(KeyCode::Space) => {
                        let _ = self.tx.send(ThreadCommand::Pause);
                    }
                    PhysicalKey::Code(KeyCode::Backspace) => {
                        let _ = self.tx.send(ThreadCommand::Reset);
                    }
                    PhysicalKey::Code(KeyCode::ArrowLeft) => {
                        self.camera_speed.x += 1.0;
                    }
                    PhysicalKey::Code(KeyCode::ArrowRight) => {
                        self.camera_speed.x -= 1.0;
                    }
                    PhysicalKey::Code(KeyCode::ArrowUp) => {
                        self.camera_speed.y += 1.0;
                    }
                    PhysicalKey::Code(KeyCode::ArrowDown) => {
                        self.camera_speed.y -= 1.0;
                    }
                    _ => {}
                },
                ElementState::Released => match event.physical_key {
                    PhysicalKey::Code(KeyCode::ArrowLeft)
                    | PhysicalKey::Code(KeyCode::ArrowRight) => {
                        self.camera_speed.x *= 0.1;
                    }
                    PhysicalKey::Code(KeyCode::ArrowUp) | PhysicalKey::Code(KeyCode::ArrowDown) => {
                        self.camera_speed.y *= 0.1;
                    }
                    _ => {}
                },
            },

            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } => {
                if state == ElementState::Pressed {
                    self.left_mouse_down = true;
                    self.pending_drag_start = true;
                } else {
                    self.left_mouse_down = false;
                    self.pending_drag_start = false;
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                if self.left_mouse_down {
                    if !self.pending_drag_start {
                        let dx = position.x - self.last_mouse_pos.x;
                        let dy = position.y - self.last_mouse_pos.y;
                        self.camera_pos.x += dx;
                        self.camera_pos.y += dy;
                    } else {
                        self.pending_drag_start = false;
                    }
                    self.last_mouse_pos = position;
                }
            }

            WindowEvent::MouseWheel { delta, .. } => {
                let y = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(p) => p.y / 50.0,
                };
                self.camera_pos.z += y * 10.0;
            }

            WindowEvent::Resized(physical_size) => {
                if let Some(ref mut wgpu) = self.wgpu {
                    wgpu.resize(physical_size);
                }
            }

            WindowEvent::RedrawRequested => {
                self.camera_pos.x += self.camera_speed.x;
                self.camera_pos.y += self.camera_speed.y;

                let world_copy = self.world.lock().unwrap().clone();
                let mut instances = Vec::with_capacity(world_copy.stars.len());

                for star in &world_copy.stars {
                    let pos_z = star.position.z - self.camera_pos.z;
                    let zoom_factor = pos_z * 2.0 / world_copy.deepness as f64;

                    let mut size = (2.0 - zoom_factor) * world_copy.star_size;
                    let mut alpha = 255.0;
                    if zoom_factor > 0.0 {
                        alpha /= zoom_factor;
                    }
                    if alpha < 0.0 {
                        alpha = 0.0;
                    } else if alpha > 255.0 {
                        alpha = 255.0;
                    }

                    if size < 1.0 {
                        size = 1.0;
                    } else if size > 65535.0 {
                        size = 65535.0;
                    }

                    if size < world_copy.star_size * 2.0 {
                        let pos_x = world_copy.width_2
                            + (self.camera_pos.x + star.position.x) / zoom_factor;
                        let pos_y = world_copy.height_2
                            + (self.camera_pos.y + star.position.y) / zoom_factor;

                        instances.push(StarInstance {
                            center: [pos_x as f32, pos_y as f32],
                            size_alpha: [size as f32, (alpha / 255.0) as f32],
                        });
                    }
                }

                if let Some(ref mut wgpu) = self.wgpu {
                    wgpu.render(&instances);
                }

                let visible_counter = world_copy.count_visible();
                let threshold = STAR_COUNT / 2;
                if visible_counter < threshold {
                    let _ = self.tx.send(ThreadCommand::Reset);
                }
            }

            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(ref window) = self.window {
            window.request_redraw();
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new();
    let _ = event_loop.run_app(&mut app);
}
