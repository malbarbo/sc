#include <cstdio>
#include <vector>

int main() {
    std::vector<int> v;
    for (int i = 0; i < 3; i++)
        v.push_back(i);
    int n = 0;
    for (auto it = v.begin(); it <= v.end(); ++it)
        n += *it >= 0 || *it < 0;
    printf("%d\n", n);
}
