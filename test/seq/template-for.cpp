#include <cstdio>
//%%
constexpr int a[]{1, 2, 3};
//%%
template for (constexpr int x : a) { std::printf("%d\n", x); }
//%%
template for (constexpr int x : a) { static int s = x; std::printf("%d\n", s); }
//%%
template for (constexpr int x : a) { auto f = [] { return x; }; std::printf("%d\n", f()); }
//%%
int main() {}
