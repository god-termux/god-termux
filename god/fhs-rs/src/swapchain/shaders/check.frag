#version 450
// Узор, который процессор повторяет точь-в-точь.
layout(location = 0) flat in vec4 color;
layout(location = 0) out vec4 result;
void main() {
    ivec2 p = ivec2(gl_FragCoord.xy);
    result = vec4((p.x * 7 + p.y * 3) & 255, (p.x ^ p.y) & 255, (p.x + p.y * 5) & 255, 255) / 255.0;
}
