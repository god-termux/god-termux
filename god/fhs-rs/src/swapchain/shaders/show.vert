#version 450
// Окно проверки: весь кадр, время уходит в цвет.
layout(location = 0) flat out vec4 color;
layout(push_constant) uniform Push { float shift; } push;
void main() {
    color = vec4(push.shift);
    gl_Position = vec4(vec2((gl_VertexIndex << 1) & 2, gl_VertexIndex & 2) * 2.0 - 1.0, 0.0, 1.0);
}
