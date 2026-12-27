#version 450
// Треугольник на весь кадр. Номер слоя меняет цвет, чтобы слои не были одинаковыми.
layout(location = 0) flat out vec4 color;
layout(push_constant) uniform Push { float shift; } push;
void main() {
    float n = float(gl_InstanceIndex) * 0.37 + push.shift;
    color = vec4(fract(n), fract(n * 1.7), fract(n * 2.3), 0.25);
    gl_Position = vec4(vec2((gl_VertexIndex << 1) & 2, gl_VertexIndex & 2) * 2.0 - 1.0, 0.0, 1.0);
}
