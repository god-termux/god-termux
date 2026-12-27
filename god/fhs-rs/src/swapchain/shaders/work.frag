#version 450
// 512 шагов по 8 операций на точку. Числа остаются конечными: растут не больше чем на 4 % за шаг.
layout(location = 0) flat in vec4 color;
layout(location = 0) out vec4 result;
void main() {
    vec4 a = gl_FragCoord.xyxy * 0.001, b = color, k = vec4(0.28) + color * 0.01;
    for (int i = 0; i < 128; i++) {
        a = a * k + b;
        b = b * k - a;
        a = a * k + b;
        b = b * k - a;
    }
    result = fract(a + b);
}
