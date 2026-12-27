#version 450
// Сетка мелких треугольников, 400 в ряд.
layout(location = 0) flat out vec4 color;
layout(push_constant) uniform Push { float shift; } push;
void main() {
    int id = gl_VertexIndex / 3, corner = gl_VertexIndex % 3;
    vec2 cell = vec2(id % 400, id / 400) + vec2(corner == 1, corner == 2) * 0.9;
    color = vec4(fract(float(id) * 0.013 + push.shift), fract(float(id) * 0.0071), 0.5, 1.0);
    gl_Position = vec4(cell / vec2(400.0, 500.0) * 2.0 - 1.0, 0.0, 1.0);
}
