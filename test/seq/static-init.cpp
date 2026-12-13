#include <cstdio>
//%%
int n = 2;
//%%
static int k = n * 2;
//%%
const int c = n + 1;
//%%
namespace { int q = n + 3; }
//%%
n = 10;
//%%
int main() { std::printf("%d %d %d\n", k, c, q); }
